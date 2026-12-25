// SPDX-License-Identifier: MIT

use super::{Beside, Card, Place};
use crate::{
    notifications::MAX_CARDS,
    ui::{Edges, LayerArea, bar_strip},
};
use crowbar_theme::style::SurfaceStyle;
use crowbar_ui::Typeface;
use gpui::{App, Font, Pixels, Size, TextRun, WindowTextSystem, px};

pub(super) const WIDTH: f32 = 320.;
pub(super) const EDGE: f32 = 12.;
pub(super) const PAD_X: f32 = 13.;
pub(super) const APP_LINE: f32 = 16.;
pub(super) const SUMMARY_LINE: f32 = 18.;
pub(super) const BODY_LINE: f32 = 17.;
pub(super) const SUMMARY_SIZE: f32 = 13.5;
pub(super) const BODY_SIZE: f32 = 12.5;

const SUMMARY_LINES: usize = 2;
const BODY_LINES: usize = 4;
const BORDER: f32 = 1.;
const BUTTON_LINE: f32 = 16.;
const BUTTON_PAD: f32 = 5.;
const BUTTON_GAP: f32 = 4.;
pub(super) const BUTTON_SIZE: f32 = 12.;

pub(super) fn button_height(face: Typeface) -> f32 {
    f32::from(face.line(BUTTON_LINE)) + 2. * BUTTON_PAD
}

#[derive(Clone, Copy)]
pub(super) struct Spacing {
    pub pad: f32,
    pub row_gap: f32,
    pub gap: f32,
}

const REGULAR: Spacing = Spacing {
    pad: 10.,
    row_gap: 3.,
    gap: 8.,
};
const COMPACT: Spacing = Spacing {
    pad: 7.,
    row_gap: 2.,
    gap: 6.,
};

#[derive(Clone, Copy, Default)]
pub(super) struct Lines {
    pub summary: usize,
    pub body: usize,
    pub more_summary: bool,
    pub more_body: bool,
    pub buttons: bool,
}

impl Lines {
    pub(super) fn height(self, spacing: Spacing, face: Typeface) -> f32 {
        let mut height = 2. * (spacing.pad + BORDER) + f32::from(face.line(APP_LINE));
        if self.summary > 0 {
            height += spacing.row_gap + self.summary as f32 * f32::from(face.line(SUMMARY_LINE));
        }
        if self.body > 0 {
            height += spacing.row_gap + self.body as f32 * f32::from(face.line(BODY_LINE));
        }
        if self.buttons {
            height += spacing.row_gap + BUTTON_GAP + button_height(face);
        }
        height
    }

    fn shorten(&mut self) {
        if self.body > 1 || self.summary <= 1 {
            self.body -= 1;
            self.more_body = true;
        } else {
            self.summary -= 1;
            self.more_summary = true;
        }
    }
}

fn line_count(system: &WindowTextSystem, text: &str, size: Pixels, font: Font, width: Pixels, max: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let run = TextRun {
        len: text.len(),
        font,
        ..Default::default()
    };
    system
        .shape_text(text.to_owned().into(), size, &[run], Some(width), Some(max + 1))
        .map_or(max + 1, |lines| {
            lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum()
        })
}

pub(super) struct Layout {
    pub display: Size<Pixels>,
    pub face: Typeface,
    pub style: SurfaceStyle,
    width: f32,
    pub spacing: Spacing,
    pub pad_x: f32,
    edge: f32,
    pub rows: Vec<Lines>,
    pub inline: bool,
}

pub(super) fn right(agent: Option<Beside>) -> f32 {
    EDGE + agent
        .filter(|at| at.display - at.drawer >= WIDTH + 2. * EDGE)
        .map_or(0., |at| at.drawer)
}

impl Layout {
    pub(super) fn fit(cards: &[Card], display: Size<Pixels>, face: Typeface, style: SurfaceStyle, cx: &App) -> Self {
        let system = WindowTextSystem::new(cx.text_system().clone());
        let area = LayerArea::new(display).between(Edges::new(face.text_size, style));
        let width = area.width_inside(EDGE, WIDTH);
        let pad_x = if width < WIDTH { 8. } else { PAD_X };
        let text_width = px((width - 2. * (pad_x + BORDER)).max(1.));
        let space = area.usable_height();
        let count = MAX_CARDS as f32;
        let spare = space - count * (f32::from(face.line(APP_LINE)) + 2. * BORDER);
        let edge = (spare / (count + 1.)).floor().clamp(1., EDGE);
        let rows = cards
            .iter()
            .map(|card| {
                let summary = line_count(
                    &system,
                    &card.summary,
                    face.px(SUMMARY_SIZE),
                    Font {
                        weight: face.emphasis(),
                        ..face.font()
                    },
                    text_width,
                    SUMMARY_LINES,
                );
                let body = line_count(
                    &system,
                    &card.body,
                    face.px(BODY_SIZE),
                    face.font(),
                    text_width,
                    BODY_LINES,
                );
                Lines {
                    summary: summary.min(SUMMARY_LINES),
                    body: body.min(BODY_LINES),
                    more_summary: summary > SUMMARY_LINES,
                    more_body: body > BODY_LINES,
                    buttons: !card.actions.is_empty(),
                }
            })
            .collect();
        let mut layout = Self {
            display,
            face,
            style,
            width,
            rows,
            edge,
            pad_x,
            spacing: REGULAR,
            inline: false,
        };
        layout.fit_height(space - 2. * edge);
        layout
    }

    fn height(&self) -> f32 {
        self.rows
            .iter()
            .map(|row| row.height(self.spacing, self.face))
            .sum::<f32>()
            + self.spacing.gap * self.rows.len().saturating_sub(1) as f32
    }

    fn fit_height(&mut self, available: f32) {
        if self.rows.is_empty() || self.height() <= available {
            return;
        }
        self.spacing = COMPACT;
        self.spacing.gap = self.spacing.gap.min(self.edge);
        let count = self.rows.len() as f32;
        let padding = |excess: f32| COMPACT.pad - (excess.max(0.) / (2. * count)).ceil();
        let mut excess = self.height() - available;
        'shorten: for limit in (1..SUMMARY_LINES + BODY_LINES).rev() {
            for row in self.rows.iter_mut().rev() {
                if excess <= 0. || (limit == 1 && padding(excess) >= 1.) {
                    break 'shorten;
                }
                if row.summary + row.body > limit {
                    let height = row.height(self.spacing, self.face);
                    row.shorten();
                    excess -= height - row.height(self.spacing, self.face);
                }
            }
        }
        if padding(excess) < 1. {
            self.inline = true;
            self.rows.fill(Lines::default());
            excess = self.height() - available;
        }
        self.spacing.pad = padding(excess).max(0.);
    }

    pub(super) fn place(&self, agent: Option<Beside>) -> Option<Place> {
        (!self.rows.is_empty()).then(|| Place {
            width: self.width,
            height: self.height(),
            top: bar_strip(Edges::new(self.face.text_size, self.style), self.display.width.into()) + self.edge,
            right: right(agent),
        })
    }
}
