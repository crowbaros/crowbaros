// SPDX-License-Identifier: MIT
//! The shell's design tokens: one type scale (`META` to `HEADING`), one
//! spacing scale on 4 px, one radius scale, the height of a control, and the
//! fills mixed from two of the theme's roles (`theme::Palette`).

use gpui::{prelude::*, *};

use crate::theme::Palette;

/// Times, states, key hints, and labels over a block.
pub(crate) const META: f32 = 11.;
/// Secondary lines, and mono text.
pub(crate) const SMALL: f32 = 12.;
/// Controls, rows, and titles in a bar.
pub(crate) const UI: f32 = 13.;
/// What the person and the Agent say.
pub(crate) const BODY: f32 = 14.;
pub(crate) const BODY_LINE: f32 = 22.;
/// A view's own title.
pub(crate) const TITLE: f32 = 16.;
pub(crate) const HEADING: f32 = 18.;

pub(crate) const RADIUS_S: f32 = 6.;
pub(crate) const RADIUS_M: f32 = 8.;
pub(crate) const RADIUS_L: f32 = 12.;

/// The height of every control in a bar or a row of buttons.
pub(crate) const CONTROL: f32 = 28.;

/// Keyboard focus on a button: a dashed border in the focus colour.
pub(crate) fn button_focus(p: Palette) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    move |s| s.border_dashed().border_color(rgb(p.focus))
}

/// A colour `t` of the way from `a` to `b`.
pub(crate) fn mix(a: u32, b: u32, t: f32) -> u32 {
    crowbar_theme::mix(a, b, f64::from(t))
}

/// The fill under the pointer, and of the row that is picked: between the
/// canvas and the surface in the dark, and the surface itself in the light.
pub(crate) fn hover_fill(p: Palette) -> u32 {
    if p.is_dark() {
        mix(p.canvas, p.surface, 0.7)
    } else {
        p.surface
    }
}

/// The fill of a block that sits in the thread: code, and what an act gave.
pub(crate) fn block_fill(p: Palette) -> u32 {
    if p.is_dark() {
        mix(p.canvas, p.surface, 0.55)
    } else {
        p.surface
    }
}

/// A quiet line between two parts of one surface.
pub(crate) fn hairline(p: Palette) -> u32 {
    mix(p.canvas, p.line, 0.75)
}

/// Readable accent colour for text, icons, and thin borders on canvas/surface:
/// `p.accent` on dark grounds and `p.focus` on light grounds, adjusted with
/// `ensure_contrast` when needed so every built-in or custom theme keeps
/// WCAG-AA (`>= 4.5`) contrast even on tinted share chips and rows.
pub(crate) fn accent_ink(p: Palette) -> u32 {
    if p.is_dark() {
        let tinted = mix(p.elevated(), p.accent, 0.14);
        crowbar_theme::ensure_contrast(p.accent, tinted, 4.5)
    } else {
        let tinted = mix(p.surface, p.focus, 0.09);
        let first = crowbar_theme::ensure_contrast(p.focus, tinted, 4.5);
        crowbar_theme::ensure_contrast(first, mix(p.surface, first, 0.09), 4.5)
    }
}

/// The words a quote takes, where they are shown among the text around
/// them on `ground`: an opaque fill a little way from `ground` towards the
/// focus colour, lighter than a live selection, and the words' `ink` moved
/// only as far as it must to read at 4.5:1 or better on that fill.
pub(crate) fn quote_mark(p: Palette, ground: u32, ink: u32) -> (u32, u32) {
    let fill = mix(ground, p.focus, if p.is_dark() { 0.16 } else { 0.1 });
    (fill, crowbar_theme::ensure_contrast(ink, fill, 4.5))
}

/// The fill of a field to write in.
pub(crate) fn field_fill(p: Palette) -> u32 {
    if p.is_dark() {
        mix(p.canvas, p.surface, 0.6)
    } else {
        p.elevated()
    }
}
