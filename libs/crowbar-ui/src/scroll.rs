// SPDX-License-Identifier: MIT

use gpui::{ScrollHandle, canvas, point, prelude::*, px};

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
