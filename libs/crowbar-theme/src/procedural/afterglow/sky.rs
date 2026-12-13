// SPDX-License-Identifier: MIT

use super::{Field, Frame, Rgb, Study, bell, clamp, hex, ramp};

pub(super) struct Sky<'a> {
    wisps: Field<'a>,
    stops: [(f32, Rgb); 4],
    warmth: Rgb,
    center: (f32, f32),
    clouds: f32,
    sun: Option<(f32, f32)>,
}

impl<'a> Sky<'a> {
    pub(super) fn new(
        study: &mut Study<'a>,
        stops: [(f32, u32); 4],
        warmth: u32,
        center: (f32, f32),
        clouds: f32,
        sun: Option<(f32, f32)>,
    ) -> Option<Self> {
        Some(Self {
            wisps: study.field([(7, 37, 1.0), (16, 105, 0.55), (57, 289, 0.23)])?,
            stops: stops.map(|(y, color)| (y, hex(color))),
            warmth: hex(warmth),
            center,
            clouds,
            sun,
        })
    }

    pub(super) fn paint(&mut self, frame: &Frame<'_>, row: usize, y: f32, line: &mut [Rgb]) -> Option<()> {
        let wisps = self.wisps.row(row)?;
        let base = ramp(y, &self.stops);
        let (cx, cy) = self.center;
        let glow = 0.65 * bell((y - cy) / 0.28);
        let clouds = self.clouds * bell((y - (cy - 0.12)) / 0.16);
        for (col, pixel) in line.iter_mut().enumerate() {
            let dx = frame.x(col) - cx;
            let warm = base.mix(self.warmth, glow * bell(dx / 0.37));
            *pixel = warm.mix(hex(0xffd8aa), clamp((wisps[col] - 0.65) * clouds * bell(dx / 0.64)));
        }
        if let Some((cy, radius)) = self.sun {
            let dy = y - cy;
            let disc = ramp(
                dy / radius,
                &[(-1.0, hex(0xfffadf)), (0.3, hex(0xffeaae)), (1.0, hex(0xffb272))],
            );
            for (col, pixel) in line.iter_mut().enumerate() {
                let dx = (frame.x(col) - cx) * frame.full_width / frame.full_height;
                let distance = dx.hypot(dy) - radius;
                let outside = distance.max(0.0);
                *pixel = pixel
                    .mix(hex(0xffc16c), 0.45 * (-outside / 0.087).exp())
                    .mix(hex(0xfff3be), 0.18 * (-outside / 0.012).exp())
                    .mix(disc, clamp(0.5 - distance * frame.full_height));
            }
        }
        Some(())
    }
}
