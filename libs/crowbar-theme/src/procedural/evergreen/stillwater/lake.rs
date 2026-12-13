// SPDX-License-Identifier: MIT

use super::{Field, Frame, LAKE, Rgb, Study, clamp, field, glow, grain, ink, x, y};
use crate::procedural::{color::rgb, evergreen::HEIGHT, random::Random};

pub(super) struct Lake<'a> {
    pub(super) horizon: usize,
    first: usize,
    source: Vec<[u8; 3]>,
    wave: Field<'a>,
    drift: Field<'a>,
}

fn source_row(frame: &Frame<'_>, horizon: usize, y: f32, wave: f32, drift: f32) -> f32 {
    let distance = (y - LAKE) / (HEIGHT - LAKE);
    let source = 2.0 * LAKE - y + (0.01 + distance) * (41.0 * wave + 18.0 * drift);
    let top = (frame.full_height - frame.height as f32) * 0.5;
    ((source + 0.5) * (frame.full_height / HEIGHT) - 0.5 - top).clamp(0.0, horizon.saturating_sub(2) as f32)
}

impl<'a> Lake<'a> {
    pub(super) fn new(frame: &Frame<'_>, study: &mut Study<'a>) -> Option<Self> {
        let horizon = (1..frame.height)
            .find(|&row| y(frame, row) + 0.5 >= LAKE)
            .unwrap_or(frame.height);
        let mut wave = field(study, 29, 356, 3, 0.72)?;
        let mut drift = field(study, 8, 109, 4, 0.63)?;
        let mut first = horizon;
        for row in horizon..frame.height {
            frame.check()?;
            let y = y(frame, row);
            for (&w, &d) in wave.row(row)?.iter().zip(drift.row(row)?) {
                first = first.min(source_row(frame, horizon, y, w, d) as usize);
            }
        }
        frame.check()?;
        let mut source = Vec::new();
        source.try_reserve_exact(frame.width * (horizon - first)).ok()?;
        Some(Self {
            horizon,
            first,
            source,
            wave,
            drift,
        })
    }

    pub(super) fn reflect(&mut self, row: usize, color: Rgb) {
        if row >= self.first {
            let [r, g, b, _] = color.pixel(0.0);
            self.source.push([r, g, b]);
        }
    }

    pub(super) fn paint(&mut self, frame: &Frame<'_>, rng: &mut Random, pixels: &mut Vec<u8>) -> Option<()> {
        let scale = frame.full_height / HEIGHT;
        for row in self.horizon..frame.height {
            frame.check()?;
            let y = y(frame, row);
            let distance = (y - LAKE) / (HEIGHT - LAKE);
            let wave = self.wave.row(row)?;
            let drift = self.drift.row(row)?;
            let mut previous = Rgb::default();
            for col in 0..frame.width {
                let wave = wave[col];
                let drift = drift[col];
                let sx = ((col as f32 + 16.0 * distance * drift * scale) as usize).min(frame.width - 1);
                let source = source_row(frame, self.horizon, y, wave, drift);
                let sample = |i: usize| {
                    let [r, g, b] = self.source[(i.min(self.horizon - 1) - self.first) * frame.width + sx];
                    rgb(r, g, b)
                };
                let sy = source as usize;
                let reflection = sample(sy).mix(sample(sy + 1), source.fract());
                let glint = glow(x(frame, col), y, 1140.0, 946.0, 270.0, 205.0) * clamp((wave + drift - 1.45) * 1.7);
                let water = reflection
                    .mix(ink(0x32665e), 0.052 + 0.67 * distance)
                    .mix(ink(0xfff4d9), 0.57 * glint)
                    + rgb(1, 1, 1) * ((wave * 3.0 + drift * 2.0) * (distance + 0.3));
                let color = if col == 0 { water } else { water.mix(previous, 0.35) };
                previous = water;
                pixels.extend_from_slice(&grain(color, rng));
            }
        }
        Some(())
    }
}
