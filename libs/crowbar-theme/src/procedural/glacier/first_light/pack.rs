// SPDX-License-Identifier: MIT

use super::super::super::{bloom::bloom, color::unit, patch::Patch, shape::fill_convex};
use super::super::{Frame, HEIGHT, Random, Rgb, WIDTH, hex};
use std::f64::consts::TAU;

pub(super) struct Pack {
    floes: Patch,
    deep: usize,
    shallow: usize,
}

impl Pack {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random) -> Option<Self> {
        let mut floes = Patch::new(frame, 0.0..1.0, 0.55..1.0)?;
        let bounds = floes.bounds(frame);
        for (cx, cy, scale) in [
            (2024.0, 952.0, 95.0),
            (514.0, 1057.0, 133.0),
            (1588.0, 891.0, 41.0),
            (2328.0, 1155.0, 212.0),
            (146.0, 1204.0, 174.0),
        ] {
            for i in 0..31 {
                frame.check()?;
                let size = scale / (1.0 + f64::from(i) * 0.42);
                let x = if i == 0 {
                    cx
                } else {
                    cx + rng.normal64() * (scale * 1.3)
                };
                let y = if i == 0 {
                    cy
                } else {
                    cy + rng.normal64() * (scale * 0.29)
                };
                let rotation = rng.uniform();
                let project = |x: f64, y: f64| {
                    let (col, row) = frame.project(x / f64::from(WIDTH), y / f64::from(HEIGHT));
                    floes.local((if x < 0.0 { col.ceil() } else { col }, row))
                };
                let center = project(x, y);
                let points: [_; 10] = std::array::from_fn(|n| {
                    let angle = n as f64 * (TAU / 10.0) + rotation;
                    let radius = size * (0.62 + rng.uniform() * (1.1 - 0.62));
                    let x = x + angle.cos() * radius;
                    let y = y + angle.sin() * radius * 0.077;
                    project(x, y)
                });
                let value = 91 + (147.0 * rng.fraction()) as u8;
                let mut previous = points[points.len() - 1];
                for point in points {
                    fill_convex(&bounds, &mut floes.values, &[center, previous, point], value)?;
                    previous = point;
                }
            }
        }
        if !floes.values.is_empty() {
            bloom(&bounds, &mut floes.values, 0.68 / HEIGHT)?;
        }
        let scale = frame.full_height / HEIGHT;
        Some(Self {
            floes,
            deep: (5.0 * scale).round() as usize,
            shallow: (3.0 * scale).round() as usize,
        })
    }

    pub(super) fn blend(&self, col: usize, row: usize, water: Rgb) -> Rgb {
        let cover = |dy| {
            self.floes
                .index(col, row.saturating_sub(dy))
                .map_or(0.0, |i| unit(self.floes.values[i]))
        };
        water
            .mix(hex(0x0f4c75), cover(self.deep))
            .mix(hex(0x6ebed9), cover(self.shallow))
            .mix(hex(0xebfaff), cover(0))
    }
}
