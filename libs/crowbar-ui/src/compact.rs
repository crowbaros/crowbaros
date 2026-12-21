// SPDX-License-Identifier: MIT

use crate::{TextInput, UiPalette};
use crowbar_theme::{
    contrast_ratio,
    personalization::{Accent, Resolved},
};
use gpui::{
    App, BoxShadow, Div, Entity, Focusable, MouseButton, Stateful, Window, div, prelude::*, px, rgb, rgba,
    transparent_black,
};

/// Named personal accent choices available in Settings.
pub const SWATCHES: [(&str, Accent); 5] = [
    ("Blue", Accent::from_rgb(0x58, 0x7d, 0xfb)),
    ("Orange", Accent::from_rgb(0xff, 0x8c, 0x42)),
    ("Green", Accent::from_rgb(0x46, 0xc9, 0x92)),
    ("Violet", Accent::from_rgb(0xae, 0x8a, 0xff)),
    ("Rose", Accent::from_rgb(0xf4, 0x73, 0x96)),
];

/// The chosen swatch and its source, including any adjustment on this desktop.
pub fn accent_caption(accent: Resolved<Accent>) -> String {
    let source = accent.choice_source.label();
    let mut caption = SWATCHES
        .iter()
        .find(|(_, color)| *color == accent.choice)
        .map_or_else(|| source.to_owned(), |(name, _)| format!("{name} · {source}"));
    if accent.source != accent.choice_source {
        caption.push_str(" · ");
        caption.push_str(accent.source.label());
    }
    caption
}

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
        .on_mouse_down(MouseButton::Left, move |_, w, cx| w.focus(&focus, cx))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_that_blend_into_the_panel_keep_the_original_fill_and_a_visible_edge() {
        for sample in crowbar_theme::review::variants() {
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
