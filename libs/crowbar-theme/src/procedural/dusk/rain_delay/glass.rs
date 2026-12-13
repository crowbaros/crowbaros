// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Random, WIDTH, filled};

pub(super) struct Glass {
    heights: Vec<f32>,
    width: usize,
    scale: f32,
    full_width: bool,
    full_height: bool,
}

fn coordinates(frame: &Frame<'_>, length: usize, extent: f32, scene: f32) -> Option<Vec<f64>> {
    let mut values = filled(length, 0.0)?;
    let step = f64::from(scene) / f64::from(extent);
    let origin = f64::from(scene) * 0.5 - 0.5;
    for (i, value) in values.iter_mut().enumerate() {
        if i % 2048 == 0 {
            frame.check()?;
        }
        *value = origin + (i as f64 + 0.5 - length as f64 * 0.5) * step;
    }
    Some(values)
}

fn span(axis: &[f64], start: f64, end: f64) -> std::ops::Range<usize> {
    axis.partition_point(|&x| x < start)..axis.partition_point(|&x| x < end)
}

impl Glass {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random) -> Option<Self> {
        let pane = Frame {
            width: frame.width + 4,
            height: frame.height + 4,
            ..*frame
        };
        let cols = coordinates(frame, pane.width, frame.full_width, WIDTH)?;
        let rows = coordinates(frame, pane.height, frame.full_height, HEIGHT)?;
        let mut glass = Self {
            heights: pane.plane(0.0)?,
            width: pane.width,
            scale: frame.full_height / HEIGHT,
            full_width: frame.full_width - (frame.width as f32) < 1.0,
            full_height: frame.full_height - (frame.height as f32) < 1.0,
        };
        for (count, low, high) in [(5200, 1.0, 3.0), (940, 3.0, 7.0), (192, 7.0, 17.0), (13, 17.0, 34.0)] {
            for i in 0..count {
                if i % 32 == 0 {
                    frame.check()?;
                }
                let drop = Droplet {
                    x: f64::from(rng.integer(0, WIDTH as i32)),
                    y: f64::from(rng.integer(0, HEIGHT as i32)),
                    radius: low + (high - low) * rng.uniform(),
                    length: 0.77 + 0.67 * rng.uniform(),
                    skew: -0.27 + 0.54 * rng.uniform(),
                };
                drop.draw(&pane, &cols, &rows, &mut glass.heights)?;
                if drop.radius > 11.0 && rng.uniform() < 0.28 {
                    let trace = (6.0 + 17.0 * rng.uniform()) * drop.radius;
                    drop.runoff(&pane, &cols, &rows, &mut glass.heights, trace)?;
                }
            }
        }
        glass.smooth(frame)?;
        Some(glass)
    }

    fn smooth(&mut self, frame: &Frame<'_>) -> Option<()> {
        let w = self.width;
        if self.full_height {
            let start = (frame.height + 1) * w;
            self.heights.copy_within(start..start + w, w);
        }
        if self.full_width {
            for line in self.heights.chunks_exact_mut(w) {
                line[1] = line[frame.width + 1];
            }
        }
        for row in (1..frame.height + 3).rev() {
            frame.check()?;
            for col in (1..frame.width + 3).rev() {
                let i = row * w + col;
                self.heights[i] = (2.0 * self.heights[i] + self.heights[i - w] + self.heights[i - 1]) * 0.25;
            }
        }
        Some(())
    }

    pub(super) fn at(&self, frame: &Frame<'_>, col: usize, row: usize) -> Option<(f32, f32, f32)> {
        let i = (row + 2) * self.width + col + 2;
        let depth = self.heights[i];
        if depth <= 0.0 {
            return None;
        }
        let gradient = |position, limit, stride, full| {
            let before = if full && position == 0 { 0 } else { stride };
            let after = if full && position + 1 == limit { 0 } else { stride };
            let slope = self.heights[i + after] - self.heights[i - before];
            slope * self.scale * if before == 0 || after == 0 { 1.0 } else { 0.5 }
        };
        Some((
            depth.min(1.0),
            gradient(col, frame.width, 1, self.full_width),
            gradient(row, frame.height, self.width, self.full_height),
        ))
    }
}

struct Droplet {
    x: f64,
    y: f64,
    radius: f64,
    length: f64,
    skew: f64,
}

impl Droplet {
    fn draw(&self, pane: &Frame<'_>, cols: &[f64], rows: &[f64], heights: &mut [f32]) -> Option<()> {
        let Self {
            x,
            y,
            radius: r,
            length,
            skew,
        } = *self;
        let reach = (2.0 * r).floor();
        let columns = span(cols, x - reach, x + reach + 1.0);
        if columns.is_empty() {
            return Some(());
        }
        for row in span(rows, y - reach, y + reach + 1.0) {
            if row % 16 == 0 {
                pane.check()?;
            }
            let v = (rows[row] - y) / (r * length);
            let offset = (3.0 * v + y).sin();
            for col in columns.clone() {
                let u = (cols[col] - x) / r + skew * v;
                let edge = (u * (1.0 - v * 0.16)).powi(2) + v * v;
                let d = edge + 0.079 * (u * 4.0 + 2.0 * v + x).sin() * offset;
                let drop = ((1.0 - d).max(0.0) * r * 0.52) as f32;
                let surface = &mut heights[row * pane.width + col];
                *surface = surface.max(drop);
            }
        }
        Some(())
    }

    fn runoff(&self, pane: &Frame<'_>, cols: &[f64], rows: &[f64], heights: &mut [f32], trace: f64) -> Option<()> {
        let Self { x, y, radius: r, .. } = *self;
        for step in (1..=trace as i32).rev().step_by(3) {
            pane.check()?;
            let offset = f64::from(step);
            if offset > y {
                continue;
            }
            for row in span(rows, y - offset, y - offset + 3.0) {
                let offset = if pane.full_height > HEIGHT {
                    (y + 1.0 - rows[row]).clamp(0.0, trace)
                } else {
                    offset
                };
                let center = x + 0.055 * offset + 5.0 * (offset / r + x).sin() + 2.0 * (offset / 8.0).sin();
                let width = (1.0 - offset / trace) * r * 0.20 + 0.65;
                let columns = span(cols, (center - 0.6 * r).trunc(), (center + 0.6 * r).trunc() + 1.0);
                for col in columns {
                    let runoff = (1.0 - ((cols[col] - center) / width).powi(2)).max(0.0) * width * 0.24;
                    let surface = &mut heights[row * pane.width + col];
                    *surface = surface.max(runoff as f32);
                }
            }
        }
        Some(())
    }
}
