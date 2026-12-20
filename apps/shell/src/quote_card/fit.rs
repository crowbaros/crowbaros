// SPDX-License-Identifier: MIT
//! How tall a quote's card is, and how much of its room the comment takes.

use crate::{composer, tokens};

pub(super) const PADDING: f32 = 12.;
pub(super) const GAP: f32 = 10.;
pub(super) const BORDER: f32 = 1.;
pub(super) const HEADER: f32 = 24.;
pub(super) const EXCERPT_LINE: f32 = 18.;
pub(super) const EXCERPT_INSET: f32 = 6.;
pub(super) const LINE: f32 = 18.;
pub(super) const DESTINATION: f32 = 52.;
/// Below this much room the excerpt shows two lines and the comment field
/// tightens its inset.
const SHORT: f32 = 288.;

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
    /// Fits a card with `parts` of optional rows above its comment and an
    /// excerpt or none into `room`.
    pub(crate) fn new(room: f32, parts: f32, excerpt: bool) -> Self {
        let short = room < SHORT;
        let mut fit = Self {
            excerpt_lines: if short { 2 } else { 4 },
            inset: if short { 4. } else { 7. },
            comment: 0.,
        };
        fit.comment = composer::whole_line_height(room - fit.around(parts, excerpt));
        fit
    }

    /// The card's height with its comment at its tallest.
    pub(crate) fn height(self, parts: f32, excerpt: bool) -> f32 {
        self.around(parts, excerpt) + self.comment
    }

    /// The field's height around its text: its inset and its border.
    pub(crate) fn field_frame(self) -> f32 {
        2. * (self.inset + BORDER)
    }

    fn around(self, parts: f32, excerpt: bool) -> f32 {
        let frame = 2. * (PADDING + BORDER) + HEADER + GAP + GAP + tokens::CONTROL;
        let excerpt = if excerpt {
            self.excerpt_lines as f32 * EXCERPT_LINE + 2. * EXCERPT_INSET + GAP
        } else {
            0.
        };
        frame + parts + excerpt + self.field_frame()
    }
}

/// The size each picture shows at, and how many lines they take, for
/// `count` pictures across a card `width` wide that may grow `tallest`.
pub(crate) fn pictures(count: usize, width: f32, tallest: f32) -> ((f32, f32), usize) {
    let inner = width - 2. * (PADDING + BORDER);
    let frame = if count == 1 {
        (inner, (tallest - 364.).clamp(72., 144.))
    } else {
        (76., 56.)
    };
    let across = ((inner + 6.) / (frame.0 + 6.)).floor().max(1.) as usize;
    (frame, count.div_ceil(across))
}
