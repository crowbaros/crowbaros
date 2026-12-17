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

/// Where the keyboard goes in the header menu of a narrow drawer: its More
/// button, its items in the order they are listed, and whether the menu
/// came up from More, which the keyboard then returns to.
pub(super) struct HeaderMenuFocus {
    pub(super) more: FocusHandle,
    pub(super) items: [FocusHandle; 3],
    pub(super) from_more: std::cell::Cell<bool>,
}

impl HeaderMenuFocus {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            more: cx.focus_handle().tab_stop(true),
            items: [(); 3].map(|()| cx.focus_handle().tab_stop(true)),
            from_more: std::cell::Cell::new(false),
        }
    }

    /// The item the keyboard steps to from where it is, among those that
    /// can be taken: the first or the last when it is outside the menu, and
    /// around the ends.
    pub(super) fn step(&self, takes: [bool; 3], forward: bool, window: &Window) -> Option<FocusHandle> {
        let order: Vec<usize> = (0..self.items.len()).filter(|&i| takes[i]).collect();
        let at = order.iter().position(|&i| self.items[i].is_focused(window));
        let next = match at {
            Some(at) if forward => order[(at + 1) % order.len()],
            Some(at) => order[(at + order.len() - 1) % order.len()],
            None if forward => *order.first()?,
            None => *order.last()?,
        };
        Some(self.items[next].clone())
    }

    pub(super) fn item_focused(&self, window: &Window) -> bool {
        self.items.iter().any(|item| item.is_focused(window))
    }

    /// Whether the keyboard is on More or on one of the menu's items.
    pub(super) fn holds_keyboard(&self, window: &Window) -> bool {
        self.more.is_focused(window) || self.item_focused(window)
    }
}
