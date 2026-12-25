// SPDX-License-Identifier: MIT

use crate::{ButtonLabel, ButtonVariant, Icon, TextInput, UiPalette, action_button};
use crowbar_theme::contrast_ratio;
use gpui::{
    App, BoxShadow, ClickEvent, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton,
    Role, SharedString, Stateful, Window, div, prelude::*, px, rgb, rgba, transparent_black,
};
use std::ops::RangeInclusive;

fn readable_on_panels(p: UiPalette, color: u32, minimum: f64) -> bool {
    [p.canvas, p.surface, p.surface_elevated].into_iter().all(|bg| {
        contrast_ratio(color, bg) >= minimum
            && contrast_ratio(color, crowbar_theme::color::selection_background(bg, p.inks.selection)) >= minimum
    })
}

/// Keep the original swatch color and outline it if it blends into the panel or selection.
pub fn color_sample(p: UiPalette, color: u32) -> Div {
    div().bg(rgb(color)).when(!readable_on_panels(p, color, 3.), |d| {
        let edge = if readable_on_panels(p, p.line, 3.) {
            p.line
        } else {
            p.muted
        };
        d.border_1().border_color(rgb(edge))
    })
}

/// An accent that remains legible against each desktop control surface.
pub fn signal(p: UiPalette) -> u32 {
    if readable_on_panels(p, p.accent, 4.5) {
        p.accent
    } else {
        p.focus
    }
}

fn ink(p: UiPalette, opacity: u8) -> gpui::Rgba {
    rgba((p.text << 8) | u32::from(opacity))
}

/// Mark a favorite design in the desktop switcher or Settings.
pub fn favorite_star(p: UiPalette) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .child(p.icon(crate::Icon::Favorite, signal(p), 16.))
}

/// A compact shortcut key for inline help.
pub fn keycap(key: &'static str, p: UiPalette) -> Div {
    div()
        .rounded(px(4.))
        .px(px(6.))
        .py(px(2.))
        .bg(ink(p, 19))
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.text))
        .font_weight(p.interface.emphasis())
        .child(key)
}

/// A shortcut hint with its keystroke separated from the action.
pub fn shortcut(key: &'static str, action: &'static str, p: UiPalette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.muted))
        .child(keycap(key, p))
        .child(action)
}

/// A small secondary action with a tinted surface and room for a short label.
pub fn quiet_action(button: Stateful<Div>, p: UiPalette) -> Stateful<Div> {
    let mut button = button
        .h(p.grow(32.))
        .rounded(px(7.))
        .px(px(8.))
        .text_size(p.interface.px(13.))
        .whitespace_nowrap()
        .border_color(transparent_black())
        .bg(ink(p, 17));
    button.style().border_style = None;
    button
}

/// A solid keyboard outline separated from an existing fill or selection mark.
pub fn focus_ring<T: Styled>(mut element: T, p: UiPalette) -> T {
    element.style().border_style = None;
    element.shadow(vec![
        BoxShadow::new(px(0.), px(0.), rgb(p.focus).into()).spread_radius(px(4.)),
        BoxShadow::new(px(0.), px(0.), rgb(p.canvas).into()).spread_radius(px(2.)),
    ])
}

/// Mark a chosen tile independently from keyboard focus.
pub fn choice_frame<T: Styled + FluentBuilder>(element: T, p: UiPalette, selected: bool, focused: bool) -> T {
    element
        .border_2()
        .border_color(if selected && !focused {
            rgb(signal(p)).into()
        } else {
            transparent_black()
        })
        .when(selected, |el| el.bg(rgba(p.selection_bg())))
        .when(focused, |el| focus_ring(el, p))
}

/// A compact field for a bare text input with an optional trailing action.
pub fn search_field(
    input: &Entity<TextInput>,
    clear: Option<Stateful<Div>>,
    p: UiPalette,
    window: &Window,
    cx: &App,
) -> Div {
    let focus = input.focus_handle(cx);
    let focused = focus.is_focused(window);
    div()
        .min_w_0()
        .h(p.grow(34.))
        .flex()
        .items_center()
        .gap(px(4.))
        .pl(px(11.))
        .pr(px(2.))
        .rounded(px(8.))
        .bg(rgb(p.surface))
        .border_2()
        .border_color(rgb(if focused { p.focus } else { p.line }))
        .when(focused, gpui::Styled::border_dashed)
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            w.focus(&focus, cx);
            w.prevent_default();
        })
        .child(div().flex_1().min_w_0().flex().child(input.clone()))
        .when_some(clear, |row, button| {
            row.child(
                button
                    .w(p.grow(28.))
                    .h(p.grow(28.))
                    .flex_shrink_0()
                    .px_0()
                    .text_size(p.interface.px(19.))
                    .bg(transparent_black()),
            )
        })
}

/// The chevron of a control that opens what is below it, down while it is
/// closed and up while it is open.
pub fn disclosure(p: UiPalette, expanded: bool) -> impl IntoElement {
    let chevron = if expanded { Icon::ChevronUp } else { Icon::ChevronDown };
    p.icon(chevron, p.text, 12.).flex_none()
}

/// One page of an app, as [`page_tab`] draws it.
pub struct PageTab<'a> {
    pub id: ElementId,
    pub icon: Icon,
    pub label: SharedString,
    pub selected: bool,
    pub focus: &'a FocusHandle,
}

/// A page's tab in an app's sidebar, or in the list a narrow window shows in
/// place of it. The caller sets its height and corners.
pub fn page_tab(
    tab: PageTab<'_>,
    p: UiPalette,
    window: &Window,
    on_activate: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let PageTab {
        id,
        icon,
        label,
        selected,
        focus,
    } = tab;
    let variant = if selected {
        ButtonVariant::Primary
    } else {
        ButtonVariant::Secondary
    };
    action_button(
        id,
        focus,
        ButtonLabel::leading(icon, label),
        p,
        window,
        variant,
        true,
        on_activate,
    )
    .role(Role::Tab)
    .aria_selected(selected)
    .line_height(p.interface.line(23.))
    .justify_start()
    .flex_none()
    .px_2()
    .when(!selected && !focus.is_focused(window), |tab| {
        tab.border_color(transparent_black())
    })
}

/// The tab that Up, Down, Home or End leads to in an upright list of `count`,
/// from the focused one. With none focused, Down and Up begin at the first and
/// the last that are in view.
pub fn page_after(
    event: &KeyDownEvent,
    focused: Option<usize>,
    in_view: RangeInclusive<usize>,
    count: usize,
) -> Option<usize> {
    if event.keystroke.modifiers.modified() || count == 0 {
        return None;
    }
    match event.keystroke.key.as_str() {
        "down" => Some(focused.map_or(*in_view.start(), |at| (at + 1) % count)),
        "up" => Some(focused.map_or(*in_view.end(), |at| (at + count - 1) % count)),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

/// One of a row of underlined tabs, as [`text_tab`] draws it.
pub struct TextTab<'a> {
    pub id: ElementId,
    pub label: SharedString,
    pub selected: bool,
    pub focus: &'a FocusHandle,
}

/// The row [`text_tab`]s stand in, named for a screen reader. The caller sets
/// its height, and takes the arrow keys.
pub fn text_tabs(id: impl Into<ElementId>, name: impl Into<SharedString>, compact: bool) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::TabList)
        .aria_label(name)
        .flex()
        .gap(px(if compact { 10. } else { 18. }))
}

/// A tab that is only its words, underlined while it is chosen, as tall as the
/// row it stands in.
pub fn text_tab(
    tab: TextTab<'_>,
    compact: bool,
    p: UiPalette,
    window: &Window,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let TextTab {
        id,
        label,
        selected,
        focus,
    } = tab;
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.clone())
        .aria_selected(selected)
        .track_focus(focus)
        .relative()
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(p.interface.px(if compact { 13. } else { 14. }))
        .font_weight(if selected {
            FontWeight::BOLD
        } else {
            p.interface.emphasis()
        })
        .text_color(rgb(if selected { p.text } else { p.muted }))
        .when(!selected, |d| d.hover(move |s| s.text_color(rgb(p.text))))
        .child(
            div()
                .px_1()
                .rounded(px(5.))
                .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
                    focus_ring(d, p)
                })
                .child(label),
        )
        .child(
            div()
                .absolute()
                .bottom(px(-1.))
                .left_1()
                .right_1()
                .h(px(2.))
                .rounded_full()
                .when(selected, |d| d.bg(rgb(signal(p)))),
        )
        .on_click(on_click)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Keystroke;

    #[test]
    fn the_arrows_go_round_a_list_of_pages_and_begin_at_what_is_in_view() {
        let press = |key: &'static str, focused, count| {
            let event = KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            page_after(&event, focused, 1..=2, count)
        };
        for count in 1..6 {
            for at in 0..count {
                let down = press("down", Some(at), count).unwrap();
                assert_eq!(press("up", Some(down), count), Some(at));
                assert!(down < count);
            }
            assert_eq!(press("home", None, count), Some(0));
            assert_eq!(press("end", None, count), Some(count - 1));
        }
        assert_eq!(press("down", None, 4), Some(1));
        assert_eq!(press("up", None, 4), Some(2));
        assert_eq!(press("ctrl-down", Some(0), 4), None);
        assert_eq!(press("left", Some(0), 4), None);
        assert_eq!(press("down", None, 0), None);
    }

    #[test]
    fn samples_that_blend_into_the_panel_keep_the_original_fill_and_a_visible_edge() {
        for sample in crowbar_theme::builtin_themes() {
            let name = sample.name;
            let p = UiPalette::from_colors(&sample.colors, sample.appearance.is_dark());
            for surface in [p.canvas, p.surface, p.surface_elevated] {
                for bg in [
                    surface,
                    crowbar_theme::color::selection_background(surface, p.inks.selection),
                ] {
                    let mut sample = color_sample(p, bg);
                    let mut raw = div().bg(rgb(bg));
                    assert_eq!(sample.style().background, raw.style().background, "{name}");
                    let edge = sample.style().border_color.expect("sample needs an outline");
                    assert!(
                        [p.line, p.muted]
                            .into_iter()
                            .any(|c| { edge == rgb(c).into() && contrast_ratio(c, bg) >= 3. }),
                        "{name} {bg:06x}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_selected_tile_uses_one_ring_and_keeps_its_inset_when_focused() {
        let p = UiPalette::default();
        let mut tile = choice_frame(div(), p, true, false);
        let mut focused = choice_frame(div(), p, true, true);
        let mut plain = choice_frame(div(), p, false, false);
        assert_ne!(tile.style().border_color, plain.style().border_color);
        assert_eq!(focused.style().border_color, plain.style().border_color);
        assert_eq!(tile.style().border_widths.top, focused.style().border_widths.top);
        assert_eq!(plain.style().border_widths.top, focused.style().border_widths.top);
        let shadows = focused.style().box_shadow.as_ref().unwrap();
        assert_eq!(shadows[0].color, rgb(p.focus).into());
        assert_eq!(shadows[1].color, rgb(p.canvas).into());
        assert!(shadows[0].spread_radius > shadows[1].spread_radius);
        assert_eq!(focused.style().background, tile.style().background);
        assert_ne!(focused.style().background, plain.style().background);
    }
}
