// SPDX-License-Identifier: MIT
use gpui::{prelude::*, *};

#[derive(Default)]
pub(super) struct PickerFocus {
    pub(super) focused: bool,
    pub(super) reveal: bool,
}

pub(super) fn track_picker_focus(
    button: Stateful<Div>,
    window: &mut Window,
    cx: &mut App,
) -> (Stateful<Div>, PickerFocus) {
    let Some(id) = Element::id(&button) else {
        return (button, PickerFocus::default());
    };
    let state = window.use_keyed_state(id, cx, |_, cx| {
        (cx.focus_handle().tab_stop(true), std::cell::Cell::new(None))
    });
    let (focus, previous) = state.read(cx);
    let size = focus.is_focused(window).then(|| window.viewport_size());
    (
        button.track_focus(focus),
        PickerFocus {
            focused: size.is_some(),
            reveal: previous.replace(size) != size && size.is_some(),
        },
    )
}

pub(super) fn reveal_on_focus(
    button: Stateful<Div>,
    scrolls: &[&ScrollHandle],
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let (button, focus) = track_picker_focus(button, window, cx);
    button.when(focus.reveal, |d| d.child(reveal_picker_row(scrolls)))
}

pub(super) fn reveal_picker_row(scrolls: &[&ScrollHandle]) -> Canvas<()> {
    let scrolls = scrolls.iter().copied().cloned().collect::<Vec<_>>();
    canvas(
        move |mut target, window, _| {
            for scroll in scrolls {
                let clip = scroll.bounds();
                let top = clip.top() + px(2.);
                let bottom = clip.bottom() - px(2.);
                let dy = if target.top() < top || target.size.height > bottom - top {
                    top - target.top()
                } else if target.bottom() > bottom {
                    bottom - target.bottom()
                } else {
                    continue;
                };
                let old = scroll.offset().y;
                let y = (old + dy).clamp(-scroll.max_offset().y, px(0.));
                if y != old {
                    scroll.set_offset(point(px(0.), y));
                    target.origin.y += y - old;
                    window.request_animation_frame();
                }
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}
