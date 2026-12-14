// SPDX-License-Identifier: MIT

use crate::theme::Palette;
use gpui::{
    App, Bounds, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollHandle, Window, canvas, fill, point, prelude::*, px, rgba, size,
};

pub(crate) fn bar(handle: &ScrollHandle, p: Palette, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let dragging = window.use_state(cx, |_, _| None::<Pixels>);
    let scroll = handle.clone();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |track, hit, window, cx| {
            let hidden = scroll.max_offset().y;
            let visible = scroll.bounds().size.height;
            let length = track.size.height;
            if hidden <= px(0.) || length <= px(24.) {
                return;
            }
            let thumb = (length * (visible / (visible + hidden))).max(px(24.));
            let travel = length - thumb;
            let top = track.top() + travel * (-scroll.offset().y / hidden).clamp(0., 1.);
            let hover = hit.is_hovered(window) || dragging.read(cx).is_some();
            let width = px(if hover { 7. } else { 5. });
            let bounds = Bounds::new(point(track.center().x - width * 0.5, top), size(width, thumb));
            let color = rgba((p.text << 8) | if hover { 0x90 } else { 0x55 });
            window.paint_quad(fill(bounds, color).corner_radii(width * 0.5));
            let grab = dragging.clone();
            let handle = scroll.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hit.is_hovered(window) {
                    return;
                }
                let offset = event.position.y - top;
                if (px(0.)..=thumb).contains(&offset) {
                    grab.update(cx, |value, _| *value = Some(offset));
                } else {
                    let step = if offset < px(0.) { visible } else { -visible };
                    let mut pos = handle.offset();
                    pos.y = (pos.y + step).clamp(-hidden, px(0.));
                    handle.set_offset(pos);
                }
                cx.stop_propagation();
                window.refresh();
            });
            let drag = dragging.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let Some(offset) = *drag.read(cx) else { return };
                if event.pressed_button != Some(MouseButton::Left) {
                    drag.update(cx, |value, _| *value = None);
                    return;
                }
                let fraction = ((event.position.y - track.top() - offset) / travel).clamp(0., 1.);
                scroll.set_offset(point(scroll.offset().x, -hidden * fraction));
                window.refresh();
                cx.stop_propagation();
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left && dragging.read(cx).is_some() {
                    dragging.update(cx, |value, _| *value = None);
                    window.refresh();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .right_0()
    .top(px(4.))
    .bottom(px(4.))
    .w(px(16.))
}
