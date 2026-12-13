// SPDX-License-Identifier: MIT

use super::super::super::field::filled;
use super::super::{
    Field, Frame, Rgb, Study, WIDTH, clamp, hex, layers, ramp,
    terrain::{profile, ridge, shear},
    x,
};

pub(super) struct Slopes<'a> {
    bounds: &'a Frame<'a>,
    columns: &'a Frame<'a>,
    side: Vec<f32>,
    heights: Vec<f32>,
    channels: Vec<f32>,
}

impl<'a> Slopes<'a> {
    pub(super) fn new(bounds: &'a Frame<'a>, columns: &'a Frame<'a>) -> Option<Self> {
        let mut side = filled(bounds.width, 0.0)?;
        for (col, value) in side.iter_mut().enumerate() {
            if col % 1024 == 0 {
                bounds.check()?;
            }
            *value = ((1130.0 - x(bounds, col)) / 291.0).tanh();
        }
        Some(Self {
            bounds,
            columns,
            side,
            heights: filled(bounds.width, 0.0)?,
            channels: filled(bounds.width, 0.0)?,
        })
    }

    fn light(&self, col: usize, depth: f32, rock: f32) -> f32 {
        let scale = self.bounds.full_width / WIDTH;
        let stride = (9.0 * scale).round().max(1.0) as usize;
        let last = self.bounds.width - 1;
        let side = self.side[col];
        let wide = self.heights[(col + stride).min(last)] - self.heights[col.saturating_sub(stride)];
        let shelter = wide / (2 * stride) as f32 * scale * side;
        let left = col.saturating_sub(1);
        let right = (col + 1).min(last);
        let gradient = (self.heights[right] - self.heights[left]) / (right - left).max(1) as f32;
        let detail = (gradient * scale * side).clamp(-4.0, 4.0);
        let lit = clamp(shelter * 0.41 + detail * 0.09 + 0.07 * rock - 0.18);
        let snow = clamp(depth / 240.0 - 0.51 - 0.06 * detail.abs() + 0.18 * rock);
        0.08 + 0.53 * lit + 0.35 * snow + 0.03 * detail
    }
}

pub(super) struct Mountains<'a> {
    top: f32,
    base: f32,
    palette: [u32; 5],
    ridge: Vec<(f64, f64)>,
    peaks: Vec<f32>,
    drift: Field<'a>,
    offsets: Field<'a>,
    rock: Field<'a>,
    chutes: Field<'a>,
}

impl<'a> Mountains<'a> {
    pub(super) fn new<const N: usize>(
        frame: &Frame<'_>,
        slopes: &Slopes<'a>,
        study: &mut Study<'_>,
        points: [(u16, u16); N],
        base: f32,
        palette: [u32; 5],
        roughness: f64,
    ) -> Option<Self> {
        let drift = study.field_at(slopes.bounds, layers(19, 7, 5))?;
        let offsets = study.field_at(slopes.bounds, layers(13, 7, 6))?;
        let rock = study.field_at(slopes.bounds, layers(57, 24, 5))?;
        let peaks = ridge(frame, &mut study.rng, points, roughness)?;
        let chutes = study.field_at(slopes.columns, layers(137, 15, 5))?;
        let mut ridge = Vec::new();
        ridge.try_reserve_exact(N).ok()?;
        ridge.extend(points.map(|(x, y)| {
            let (x, y) = (f64::from(x), f64::from(y));
            (x - 0.49 * y * ((1130.0 - x) / 291.0).tanh(), y)
        }));
        let top = peaks.iter().copied().fold(f32::INFINITY, f32::min) - 0.5;
        Some(Self {
            top,
            base,
            palette,
            ridge,
            peaks,
            drift,
            offsets,
            rock,
            chutes,
        })
    }

    pub(super) fn draw(&mut self, slopes: &mut Slopes<'_>, row: usize, y: f32, line: &mut [Rgb]) -> Option<()> {
        if y <= self.top || y >= self.base {
            return Some(());
        }
        let bounds = slopes.bounds;
        let drift = self.drift.row(row)?;
        let offsets = self.offsets.row(row)?;
        let rock = self.rock.row(row)?;
        for col in 0..bounds.width {
            if col % 2048 == 0 {
                bounds.check()?;
            }
            let u = x(bounds, col) - slopes.side[col] * 0.49 * y + drift[col] * 12.0;
            slopes.heights[col] = 1.1 * profile(&self.ridge, f64::from(u)) as f32 + 13.0 * offsets[col];
            slopes.channels[col] = (u + 650.0) * 0.66;
        }
        shear(slopes.columns, &mut self.chutes, row, &mut slopes.channels)?;
        for ((height, &channel), &rock) in slopes.heights.iter_mut().zip(&slopes.channels).zip(rock) {
            *height += 12.0 * channel;
            *height += 5.0 * rock;
        }
        let left = (bounds.width - line.len()) / 2;
        let depth = self.base - y;
        for (col, pixel) in line.iter_mut().enumerate() {
            let opacity = clamp((y - self.peaks[col] + 0.5) / 1.3);
            if opacity > 0.0 {
                let rock = rock[left + col];
                let light = slopes.light(left + col, depth, rock);
                let mist = (-(depth + 3.0 * rock).abs() / 121.0).exp();
                let snow = ramp(light, &self.palette).mix(hex(0xd3edf5), 0.69 * mist);
                *pixel = pixel.mix(snow, opacity);
            }
        }
        Some(())
    }
}
