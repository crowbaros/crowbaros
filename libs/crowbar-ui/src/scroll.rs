// SPDX-License-Identifier: MIT

use crate::UiPalette;
use gpui::{
    App, Bounds, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollHandle, Window, canvas, fill, point, prelude::*, px, rgba, size,
};

/// The bar beside what scrolls, which shows where it is and can be dragged. It
/// goes in the relative box that holds the scrolled element. `strong` draws it
/// with the contrast a narrow window needs, where it stands on its own.
pub fn bar(id: &'static str, handle: &ScrollHandle, p: UiPalette, strong: bool) -> impl IntoElement {
    let read = handle.clone();
    let write = handle.clone();
    track(
        id,
        p,
        strong,
        move || (read.bounds().size.height, read.max_offset().y, -read.offset().y),
        move |offset, _, _| write.set_offset(point(write.offset().x, -offset)),
    )
}

/// Scroll one page with Shift+PageUp or Shift+PageDown without moving focus.
pub fn page(handle: &ScrollHandle, event: &gpui::KeyDownEvent) -> bool {
    if event.keystroke.modifiers != gpui::Modifiers::shift() {
        return false;
    }
    read(handle, event)
}

/// Scroll text with arrows, Home, End and page keys. Returns whether the key was handled.
pub fn read(handle: &ScrollHandle, event: &gpui::KeyDownEvent) -> bool {
    let key = &event.keystroke;
    let unmodified = !key.modifiers.modified();
    if !unmodified && key.modifiers != gpui::Modifiers::shift() {
        return false;
    }
    let step = (handle.bounds().size.height - px(16.)).max(px(1.));
    let offset = handle.offset();
    let last = -handle.max_offset().y;
    let next = match key.key.as_str() {
        "pageup" => offset.y + step,
        "pagedown" => offset.y - step,
        "up" if unmodified => offset.y + px(18.),
        "down" if unmodified => offset.y - px(18.),
        "home" if unmodified => px(0.),
        "end" if unmodified => last,
        _ => return false,
    };
    handle.set_offset(point(offset.x, next.clamp(last, px(0.))));
    true
}

/// Request that the nearest following scroll view reveal this element when focused.
pub fn target<E: Styled + ParentElement>(element: E, focused: bool) -> E {
    if !focused {
        return element;
    }
    element.relative().child(
        canvas(|bounds, w, _| w.request_autoscroll(bounds), |_, (), _, _| ())
            .absolute()
            .inset_0(),
    )
}

/// Keep a focused target in view on navigation and resize. During manual scrolling,
/// move focus to the fallback if the target leaves the viewport.
pub fn follow(
    content: gpui::Div,
    handle: &ScrollHandle,
    reveal: bool,
    fallback: Option<&gpui::FocusHandle>,
) -> gpui::Div {
    let fallback = fallback.cloned();
    let handle = handle.clone();
    let previous = handle.bounds().size;
    content.on_children_prepainted(move |_, window, cx| {
        let Some(bounds) = window.take_autoscroll() else { return };
        let viewport = handle.bounds();
        if !reveal && (previous == viewport.size || previous.height == px(0.)) {
            if !viewport.contains(&bounds.center())
                && let Some(fallback) = &fallback
                && let Some(current) = window.focused(cx)
            {
                let fallback = fallback.clone();
                window.defer(cx, move |w, cx| {
                    if current.is_focused(w) {
                        w.focus(&fallback, cx);
                    }
                });
            }
            return;
        }
        let pad = ((viewport.size.height - bounds.size.height) * 0.5).clamp(px(0.), px(6.));
        let start = viewport.top() + pad - bounds.top();
        let end = viewport.bottom() - pad - bounds.bottom();
        let delta = if start > px(0.) || bounds.size.height > viewport.size.height {
            start
        } else {
            end.min(px(0.))
        };
        let offset = handle.offset();
        let next = (offset.y + delta).clamp(-handle.max_offset().y, px(0.));
        if (next - offset.y).abs() >= px(0.5) {
            handle.set_offset(point(offset.x, next));
            window.defer(cx, |w, _| w.refresh());
        }
    })
}

fn thumb_height(length: Pixels, visible: Pixels, hidden: Pixels) -> Option<Pixels> {
    if hidden <= px(0.) {
        return None;
    }
    let minimum = (length * (2. / 3.)).clamp(px(8.), px(24.));
    let thumb = (length * (visible / (visible + hidden))).max(minimum);
    (thumb < length).then_some(thumb)
}

fn track(
    id: &'static str,
    p: UiPalette,
    strong: bool,
    metrics: impl Fn() -> (Pixels, Pixels, Pixels) + 'static,
    scroll_to: impl Fn(Pixels, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let hit = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            let dragging = window.use_keyed_state(id, cx, |_, _| None::<Pixels>);
            (hit, dragging)
        },
        move |track, (hit, dragging), window, cx| {
            let (visible, hidden, offset) = metrics();
            let length = track.size.height;
            let Some(thumb) = thumb_height(length, visible, hidden) else {
                return;
            };
            let travel = length - thumb;
            let top = track.top() + travel * (offset / hidden).clamp(0., 1.);
            let hover = hit.is_hovered(window) || dragging.read(cx).is_some();
            let width = px(if hover { 7. } else { 5. });
            let bounds = Bounds::new(point(track.center().x - width * 0.5, top), size(width, thumb));
            let color = if strong {
                let base = crowbar_theme::mix(p.canvas, p.text, if hover { 0.6 } else { 0.4 });
                gpui::rgb(crowbar_theme::ensure_contrast(
                    base,
                    p.canvas,
                    if hover { 4.5 } else { 3.1 },
                ))
            } else {
                rgba((p.text << 8) | if hover { 0x90 } else { 0x55 })
            };
            window.paint_quad(fill(bounds, color).corner_radii(width * 0.5));
            let grab = dragging.clone();
            let jump = scroll_to.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hit.is_hovered(window) {
                    return;
                }
                let distance = event.position.y - top;
                if (px(0.)..=thumb).contains(&distance) {
                    grab.update(cx, |value, _| *value = Some(distance));
                } else {
                    let step = if distance < px(0.) { -visible } else { visible };
                    jump((offset + step).clamp(px(0.), hidden), window, cx);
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
                scroll_to(hidden * fraction, window, cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scroll_thumb_always_has_room_to_move() {
        assert_eq!(thumb_height(px(500.), px(508.), px(f32::EPSILON)), None);
        assert_eq!(thumb_height(px(500.), px(508.), px(508.)), Some(px(250.)));
        assert_eq!(thumb_height(px(100.), px(1.), px(20.)), Some(px(24.)));
    }
}
