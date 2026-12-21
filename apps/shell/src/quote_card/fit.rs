// SPDX-License-Identifier: MIT
//! How tall a quote's card is, and how much of its room the comment takes.

use gpui::Pixels;

use crate::{composer, theme::Palette, tokens};

pub(super) const PADDING: f32 = 12.;
pub(super) const GAP: f32 = 10.;
pub(super) const BORDER: f32 = 1.;
pub(super) const HEADER: f32 = 24.;
pub(super) const EXCERPT_INSET: f32 = 6.;
const EXCERPT_LINE: f32 = 18.;
const LINE: f32 = 18.;
const DETAIL_LINE: f32 = 17.;
const DESTINATION: f32 = 52.;
const HINT_LINE: f32 = 14.;
const SHORT: f32 = 288.;
const BESIDE_ONE_PICTURE: f32 = 364.;

pub(super) fn header(p: Palette) -> Pixels {
    p.grow(HEADER)
}

pub(super) fn control(p: Palette) -> Pixels {
    p.grow(tokens::CONTROL)
}

pub(super) fn action_row(p: Palette) -> Pixels {
    control(p).max(hint_line(p) * 2.)
}

pub(super) fn excerpt_line(p: Palette) -> Pixels {
    p.interface.line(EXCERPT_LINE)
}

pub(super) fn line(p: Palette) -> Pixels {
    p.interface.line(LINE)
}

pub(super) fn detail_line(p: Palette) -> Pixels {
    p.interface.line(DETAIL_LINE)
}

pub(super) fn hint_line(p: Palette) -> Pixels {
    p.interface.line(HINT_LINE)
}

pub(super) fn destination_row(p: Palette) -> f32 {
    DESTINATION - LINE - DETAIL_LINE + f32::from(line(p) + detail_line(p))
}

/// How a card fits the room below its top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fit {
    /// The lines the excerpt shows before it ends in an ellipsis.
    pub(crate) excerpt_lines: usize,
    /// The comment field's space above and below its text.
    pub(crate) inset: f32,
    /// The tallest the comment's text grows before it scrolls inside its
    /// field: always a whole number of lines.
    pub(crate) comment: f32,
}

impl Fit {
    /// Fits a card with `parts` of optional rows, above its comment or, for
    /// a hint on its own line, below it, and an excerpt or none into `room`
    /// at the text size of `p`.
    pub(crate) fn new(room: f32, parts: f32, excerpt: bool, p: Palette) -> Self {
        let short = room < f32::from(p.grow(SHORT));
        let mut fit = Self {
            excerpt_lines: if short { 2 } else { 4 },
            inset: if short { 4. } else { 7. },
            comment: 0.,
        };
        fit.comment = composer::whole_line_height(room - fit.around(parts, excerpt, p), p);
        fit
    }

    /// The card's height with its comment at its tallest.
    pub(crate) fn height(self, parts: f32, excerpt: bool, p: Palette) -> f32 {
        self.around(parts, excerpt, p) + self.comment
    }

    /// The field's height around its text: its inset and its border.
    pub(crate) fn field_frame(self) -> f32 {
        2. * (self.inset + BORDER)
    }

    fn around(self, parts: f32, excerpt: bool, p: Palette) -> f32 {
        let frame = 2. * (PADDING + BORDER) + f32::from(header(p)) + GAP + GAP + f32::from(action_row(p));
        let excerpt = if excerpt {
            self.excerpt_lines as f32 * f32::from(excerpt_line(p)) + 2. * EXCERPT_INSET + GAP
        } else {
            0.
        };
        frame + parts + excerpt + self.field_frame()
    }
}

/// The size each picture shows at, and how many lines they take, for
/// `count` pictures across a card `width` wide that may grow `tallest`
/// at the text size of `p`.
pub(crate) fn pictures(count: usize, width: f32, tallest: f32, p: Palette) -> ((f32, f32), usize) {
    let inner = width - 2. * (PADDING + BORDER);
    let frame = if count == 1 {
        (
            inner,
            (tallest - f32::from(p.grow(BESIDE_ONE_PICTURE))).clamp(72., 144.),
        )
    } else {
        (76., 56.)
    };
    let across = ((inner + 6.) / (frame.0 + 6.)).floor().max(1.) as usize;
    (frame, count.div_ceil(across))
}
