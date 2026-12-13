// SPDX-License-Identifier: MIT

use super::{Frame, color::Rgb, random::Random};
use std::ops::Range;

pub(super) struct Study<'a> {
    frame: &'a Frame<'a>,
    pub(super) rng: Random,
}

impl<'a> Study<'a> {
    pub(super) fn new(frame: &'a Frame<'a>, seed: u32) -> Self {
        Self {
            frame,
            rng: Random::new(seed),
        }
    }

    pub(super) fn on_frame<'b>(self, frame: &'b Frame<'b>) -> Study<'b> {
        Study { frame, rng: self.rng }
    }

    pub(super) fn finish(
        mut self,
        mut pixels: Vec<u8>,
        shade: impl Fn(usize, usize, &[u8; 4]) -> Rgb,
    ) -> Option<Vec<u8>> {
        for (row, line) in pixels.chunks_exact_mut(self.frame.width * 4).enumerate() {
            self.frame.check()?;
            for (col, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = shade(row, col, pixel).pixel(self.rng.normal());
            }
        }
        Some(pixels)
    }

    pub(super) fn noise(&mut self, scale: usize, octaves: usize, falloff: f64, stretch: f64) -> Option<Field<'a>> {
        self.field((0..octaves).map(|i| {
            let rows = scale << i;
            let cols = ((rows as f64 * 16.0 / 9.0 / stretch).round_ties_even() as usize).max(2);
            (cols, rows, falloff.powi(i as i32) as f32)
        }))
    }

    pub(super) fn field(&mut self, layers: impl IntoIterator<Item = (usize, usize, f32)>) -> Option<Field<'a>> {
        self.field_at(self.frame, layers)
    }

    pub(super) fn field_at<'b>(
        &mut self,
        frame: &'b Frame<'b>,
        layers: impl IntoIterator<Item = (usize, usize, f32)>,
    ) -> Option<Field<'b>> {
        self.build_field(frame, layers, false)
    }

    pub(super) fn field_with_origin(
        &mut self,
        layers: impl IntoIterator<Item = (usize, usize, f32)>,
    ) -> Option<Field<'a>> {
        self.build_field(self.frame, layers, true)
    }

    fn build_field<'b>(
        &mut self,
        frame: &'b Frame<'b>,
        grids: impl IntoIterator<Item = (usize, usize, f32)>,
        origin: bool,
    ) -> Option<Field<'b>> {
        let width = frame.width + usize::from(origin);
        let grids = grids.into_iter();
        let mut layers = Vec::new();
        layers.try_reserve_exact(grids.size_hint().0).ok()?;
        for (cols, rows, amplitude) in grids {
            let mut grid = Vec::new();
            grid.try_reserve_exact(rows * cols).ok()?;
            for _ in 0..rows {
                frame.check()?;
                grid.extend((0..cols).map(|_| self.rng.normal()));
            }
            let x = Axis::new(frame, cols, frame.width, frame.full_width, origin)?;
            let y = Axis::new(frame, rows, frame.height, frame.full_height, origin)?;
            layers.push(Octave {
                amplitude,
                grid,
                cols,
                cache: filled(width * y.taps, 0.0)?,
                indices: filled(y.taps, usize::MAX)?,
                x,
                y,
            });
        }
        Some(Field {
            frame,
            layers,
            line: filled(width, 0.0)?,
        })
    }

    pub(super) fn profile(&mut self, scale: usize, octaves: usize, falloff: f64) -> Option<Vec<f32>> {
        self.profile_at(scale, octaves, falloff, self.frame.width, self.frame.full_width)
    }

    pub(super) fn profile_at(
        &mut self,
        scale: usize,
        octaves: usize,
        falloff: f64,
        width: usize,
        extent: f32,
    ) -> Option<Vec<f32>> {
        let mut sum = filled(width, 0.0)?;
        let mut line = filled(width, 0.0)?;
        for i in 0..octaves {
            self.frame.check()?;
            let cols = scale << i;
            let mut grid = Vec::new();
            grid.try_reserve_exact(cols).ok()?;
            grid.extend((0..cols).map(|_| self.rng.normal()));
            Axis::new(self.frame, cols, width, extent, false)?.sample(&grid, &mut line);
            add(&mut sum, &line, falloff.powi(i as i32) as f32);
        }
        Some(sum)
    }
}

pub(super) fn filled<T: Copy>(length: usize, value: T) -> Option<Vec<T>> {
    let mut line = Vec::new();
    line.try_reserve_exact(length).ok()?;
    line.resize(length, value);
    Some(line)
}

pub(super) fn resample(frame: &Frame<'_>, grid: &[f32], length: usize, extent: f32) -> Option<Vec<f32>> {
    let mut line = filled(length, 0.0)?;
    Axis::new(frame, grid.len(), length, extent, false)?.sample(grid, &mut line);
    Some(line)
}

pub(super) struct Field<'a> {
    frame: &'a Frame<'a>,
    layers: Vec<Octave>,
    line: Vec<f32>,
}

impl Field<'_> {
    pub(super) fn sample(&self, col: usize, row: usize) -> f32 {
        let mut sum = 0.0;
        for layer in &self.layers {
            let (left, x) = layer.x.kernel(col);
            let (top, y) = layer.y.kernel(row);
            for (i, weight) in y.iter().enumerate() {
                let start = (top + i) * layer.cols + left;
                let values = &layer.grid[start..start + x.len()];
                let sample: f32 = values.iter().zip(x).map(|(p, w)| p * w).sum();
                sum += sample * (layer.amplitude * weight);
            }
        }
        sum
    }

    pub(super) fn row(&mut self, row: usize) -> Option<&[f32]> {
        self.span(row, 0..self.line.len())
    }

    pub(super) fn span(&mut self, row: usize, cols: Range<usize>) -> Option<&[f32]> {
        let line = &mut self.line[cols.clone()];
        line.fill(0.0);
        for layer in &mut self.layers {
            layer.accumulate(self.frame, row, cols.clone(), line)?;
        }
        Some(line)
    }
}

fn add(sum: &mut [f32], line: &[f32], amplitude: f32) {
    for (s, &x) in sum.iter_mut().zip(line) {
        *s += x * amplitude;
    }
}

struct Octave {
    amplitude: f32,
    grid: Vec<f32>,
    cols: usize,
    x: Axis,
    y: Axis,
    cache: Vec<f32>,
    indices: Vec<usize>,
}

impl Octave {
    fn accumulate(&mut self, frame: &Frame<'_>, row: usize, cols: Range<usize>, sum: &mut [f32]) -> Option<()> {
        let (top, weights) = self.y.kernel(row);
        for (i, &weight) in weights.iter().enumerate() {
            let index = top + i;
            let slot = index % self.y.taps;
            let width = self.x.starts.len();
            let first = slot * width;
            let line = &mut self.cache[first..first + width];
            if self.indices[slot] != index {
                frame.check()?;
                let start = index * self.cols;
                self.x.sample(&self.grid[start..start + self.cols], line);
                self.indices[slot] = index;
            }
            add(sum, &line[cols.clone()], self.amplitude * weight);
        }
        Some(())
    }
}

struct Axis {
    taps: usize,
    starts: Vec<usize>,
    weights: Vec<f32>,
}

impl Axis {
    fn new(frame: &Frame<'_>, samples: usize, length: usize, extent: f32, origin: bool) -> Option<Self> {
        let spacing = samples as f64 / f64::from(extent);
        let footprint = spacing.max(1.0);
        let taps = ((4.0 * footprint).ceil() as usize).min(samples);
        let inset = (f64::from(extent) - length as f64) * 0.5;
        let mut starts = Vec::new();
        let mut weights = Vec::new();
        let positions = origin
            .then_some(0.0)
            .into_iter()
            .chain((0..length).map(|i| inset + i as f64));
        let count = length + usize::from(origin);
        starts.try_reserve_exact(count).ok()?;
        weights.try_reserve_exact(count * taps).ok()?;
        for (i, position) in positions.enumerate() {
            if i % 1024 == 0 {
                frame.check()?;
            }
            let center = (position + 0.5) * spacing;
            let start = ((center - 2.0 * footprint + 0.5) as usize).min(samples - taps);
            starts.push(start);
            let kernel = |n: usize| cubic((n as f64 + 0.5 - center) / footprint);
            let total: f64 = (start..start + taps).map(kernel).sum();
            weights.extend((start..start + taps).map(|n| (kernel(n) / total) as f32));
        }
        Some(Self { taps, starts, weights })
    }

    fn kernel(&self, index: usize) -> (usize, &[f32]) {
        let offset = self.taps * index;
        (self.starts[index], &self.weights[offset..offset + self.taps])
    }

    fn sample(&self, grid: &[f32], line: &mut [f32]) {
        let points = line.iter_mut().zip(&self.starts);
        if self.taps == 4 {
            for ((value, &start), w) in points.zip(self.weights.as_chunks::<4>().0) {
                let p = &grid[start..start + 4];
                *value = p[0] * w[0] + p[1] * w[1] + p[2] * w[2] + p[3] * w[3];
            }
        } else {
            for ((value, &start), w) in points.zip(self.weights.chunks_exact(self.taps)) {
                *value = grid[start..start + self.taps].iter().zip(w).map(|(p, w)| p * w).sum();
            }
        }
    }
}

fn cubic(x: f64) -> f64 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}
