// SPDX-License-Identifier: MIT

use super::{Beside, Card, Place};
use crate::{
    notifications::MAX_CARDS,
    ui::{BAR_HEIGHT, DOCK_HEIGHT},
};
use gpui::{App, FontWeight, Pixels, Size, TextRun, WindowTextSystem, font, px};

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
}

impl Lines {
    pub(super) fn height(self, spacing: Spacing) -> f32 {
        let mut height = 2. * (spacing.pad + BORDER) + APP_LINE;
        if self.summary > 0 {
            height += spacing.row_gap + self.summary as f32 * SUMMARY_LINE;
        }
        if self.body > 0 {
            height += spacing.row_gap + self.body as f32 * BODY_LINE;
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

fn line_count(
    system: &WindowTextSystem,
    text: &str,
    size: f32,
    weight: FontWeight,
    width: Pixels,
    max: usize,
) -> usize {
    if text.is_empty() {
        return 0;
    }
    let mut face = font(crowbar_ui::FONT_UI);
    face.weight = weight;
    let run = TextRun {
        len: text.len(),
        font: face,
        ..Default::default()
    };
    system
        .shape_text(text.to_owned().into(), px(size), &[run], Some(width), Some(max + 1))
        .map_or(max + 1, |lines| {
            lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum()
        })
}

pub(super) struct Layout {
    pub display: Size<Pixels>,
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
    pub(super) fn fit(cards: &[Card], display: Size<Pixels>, cx: &App) -> Self {
        let system = WindowTextSystem::new(cx.text_system().clone());
        let width = Self::width(display);
        let pad_x = if width < WIDTH { 8. } else { PAD_X };
        let width = px((width - 2. * (pad_x + BORDER)).max(1.));
        let space = f32::from(display.height) - BAR_HEIGHT - DOCK_HEIGHT;
        let count = MAX_CARDS as f32;
        let spare = space - count * (APP_LINE + 2. * BORDER);
        let edge = (spare / (count + 1.)).floor().clamp(1., EDGE);
        let rows = cards
            .iter()
            .map(|card| {
                let summary = line_count(
                    &system,
                    &card.summary,
                    SUMMARY_SIZE,
                    FontWeight::SEMIBOLD,
                    width,
                    SUMMARY_LINES,
                );
                let body = line_count(&system, &card.body, BODY_SIZE, FontWeight::NORMAL, width, BODY_LINES);
                Lines {
                    summary: summary.min(SUMMARY_LINES),
                    body: body.min(BODY_LINES),
                    more_summary: summary > SUMMARY_LINES,
                    more_body: body > BODY_LINES,
                }
            })
            .collect();
        let mut layout = Self {
            display,
            rows,
            edge,
            pad_x,
            spacing: REGULAR,
            inline: false,
        };
        layout.fit_height(space - 2. * edge);
        layout
    }

    fn width(display: Size<Pixels>) -> f32 {
        (f32::from(display.width) - 2. * EDGE).clamp(1., WIDTH)
    }

    fn height(&self) -> f32 {
        self.rows.iter().map(|row| row.height(self.spacing)).sum::<f32>()
            + self.spacing.gap * self.rows.len().saturating_sub(1) as f32
    }

    fn fit_height(&mut self, available: f32) {
        if self.rows.is_empty() || self.height() <= available {
            return;
        }
        self.spacing = COMPACT;
        self.spacing.gap = self.spacing.gap.min(self.edge);
        let count = self.rows.len() as f32;
        let mut excess = self.height() - available;
        for limit in (1..SUMMARY_LINES + BODY_LINES).rev() {
            for row in self.rows.iter_mut().rev() {
                let pad = self.spacing.pad - (excess.max(0.) / (2. * count)).ceil();
                if pad >= 1. {
                    self.spacing.pad = pad;
                    return;
                }
                if row.summary + row.body > limit {
                    let height = row.height(self.spacing);
                    row.shorten();
                    excess -= height - row.height(self.spacing);
                }
            }
        }
        if excess > 0. {
            let per_card = (available - self.spacing.gap * (count - 1.)) / count;
            let text = APP_LINE + self.spacing.row_gap + SUMMARY_LINE;
            let content = if per_card >= text + 2. * (BORDER + 2.) {
                text
            } else {
                self.inline = true;
                self.rows.fill(Lines::default());
                APP_LINE
            };
            self.spacing.pad = ((per_card - content) / 2. - BORDER).floor().clamp(0., COMPACT.pad);
        }
    }

    pub(super) fn place(&self, agent: Option<Beside>) -> Option<Place> {
        (!self.rows.is_empty()).then(|| Place {
            width: Self::width(self.display),
            height: self.height(),
            top: BAR_HEIGHT + self.edge,
            right: right(agent),
        })
    }
}
