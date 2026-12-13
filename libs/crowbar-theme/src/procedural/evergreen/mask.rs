// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, filled};
use crate::procedural::{bloom::bloom, shape};
use std::f64::consts::PI;

pub(super) struct Coverage {
    width: usize,
    start: usize,
    pixels: Vec<u8>,
}

impl Coverage {
    pub(super) fn row(&self, row: usize) -> &[u8] {
        let offset = (row.saturating_sub(self.start) * self.width).min(self.pixels.len() - self.width);
        &self.pixels[offset..offset + self.width]
    }
}

pub(super) struct Mask<'a> {
    frame: Frame<'a>,
    pixels: Vec<u8>,
    scale: f64,
    left: f64,
    top: f64,
}

impl<'a> Mask<'a> {
    pub(super) fn new(frame: &Frame<'a>) -> Option<Self> {
        let double = Frame {
            width: frame.width * 2,
            height: frame.height * 2,
            full_width: frame.full_width * 2.0,
            full_height: frame.full_height * 2.0,
            ..*frame
        };
        Some(Self {
            pixels: double.plane(0)?,
            scale: f64::from(double.full_height / HEIGHT),
            left: f64::from(frame.full_width) - frame.width as f64,
            top: f64::from(frame.full_height) - frame.height as f64,
            frame: double,
        })
    }

    pub(super) fn check(&self) -> Option<()> {
        self.frame.check()
    }

    pub(super) fn ground(&mut self, heights: &[f32]) -> Option<()> {
        let mut edge = filled(heights.len(), 0)?;
        for (dst, &height) in edge.iter_mut().zip(heights) {
            *dst = (f64::from(height) * self.scale - self.top) as usize;
        }
        let first = *edge.iter().min()?;
        let last = *edge.iter().max()?;
        for (row, line) in self.pixels.chunks_exact_mut(self.frame.width).enumerate().skip(first) {
            self.frame.check()?;
            if row >= last {
                line.fill(255);
            } else {
                for (pair, &y) in line.as_chunks_mut::<2>().0.iter_mut().zip(&edge) {
                    *pair = [if row >= y { 255 } else { 0 }; 2];
                }
            }
        }
        Some(())
    }

    fn point(&self, (x, y): (f64, f64)) -> (i32, i32) {
        ((x * self.scale - self.left) as i32, (y * self.scale - self.top) as i32)
    }

    pub(super) fn polygon<const N: usize>(&mut self, points: [(f64, f64); N], value: u8) -> Option<()> {
        let points = points.map(|p| self.point(p));
        shape::fill_convex(&self.frame, &mut self.pixels, &points, value)
    }

    pub(super) fn stroke(&mut self, a: (f64, f64), b: (f64, f64), width: f64, value: u8) -> Option<()> {
        let (a, b) = (self.point(a), self.point(b));
        let width = ((width * self.scale).round() as i32).max(1);
        shape::stroke(&self.frame, &mut self.pixels, a, b, width, value)
    }

    pub(super) fn shadow(mut self, frame: &Frame<'_>) -> Option<Vec<u8>> {
        bloom(&self.frame, &mut self.pixels, 22.0 / HEIGHT)?;
        let mut result = frame.plane(0)?;
        for (src, dst) in self
            .pixels
            .chunks_exact(self.frame.width * 2)
            .zip(result.chunks_exact_mut(frame.width))
        {
            frame.check()?;
            for (v, &p) in dst.iter_mut().zip(src.iter().step_by(2)) {
                *v = p;
            }
        }
        Some(result)
    }

    pub(super) fn coverage(mut self, frame: &Frame<'_>) -> Option<Coverage> {
        let width = frame.width;
        let mut line = filled(width, 0)?;
        let mut weights = filled(width, Lanczos::default())?;
        for (col, filter) in weights.iter_mut().enumerate() {
            if col % 1024 == 0 {
                frame.check()?;
            }
            *filter = Lanczos::new(col, self.frame.width);
        }
        let top = *self.pixels.first()?;
        let bottom = *self.pixels.last()?;
        let mut first = self.frame.height;
        let mut last = 0;
        for row in 0..self.frame.height {
            frame.check()?;
            let start = row * self.frame.width;
            let input = &self.pixels[start..start + self.frame.width];
            let uniform = input.iter().all(|&v| v == input[0]);
            if !uniform || input[0] != top {
                first = first.min(row);
            }
            if !uniform || input[0] != bottom {
                last = row;
            }
            if uniform {
                line.fill(input[0]);
            } else {
                for (out, filter) in line.iter_mut().zip(&weights) {
                    let mut total = 0;
                    for (i, w) in filter.taps() {
                        total += w * i32::from(input[i]);
                    }
                    *out = rounded(total);
                }
            }
            self.pixels[row * width..(row + 1) * width].copy_from_slice(&line);
        }

        let mut sums = filled(width, 0_i32)?;
        let start = (first / 2).saturating_sub(4);
        let end = (last / 2 + 5).clamp(start + 1, frame.height);
        let bounds = Frame {
            height: end - start,
            ..*frame
        };
        let mut result = bounds.plane(0)?;
        for (row, line) in (start..end).zip(result.chunks_exact_mut(width)) {
            frame.check()?;
            sums.fill(0);
            for (i, w) in Lanczos::new(row, self.frame.height).taps() {
                let src = &self.pixels[i * width..(i + 1) * width];
                for (sum, &v) in sums.iter_mut().zip(src) {
                    *sum += w * i32::from(v);
                }
            }
            for (v, &total) in line.iter_mut().zip(&sums) {
                *v = rounded(total);
            }
        }
        Some(Coverage {
            width,
            start,
            pixels: result,
        })
    }
}

const BITS: u32 = 22;

fn rounded(total: i32) -> u8 {
    ((total + (1 << (BITS - 1))) >> BITS).clamp(0, 255) as u8
}

#[derive(Default, Clone, Copy)]
struct Lanczos {
    start: usize,
    len: usize,
    weights: [i32; 12],
}

impl Lanczos {
    fn new(index: usize, length: usize) -> Self {
        let center = 2 * index + 1;
        let start = center.saturating_sub(6);
        let len = (center + 6).min(length) - start;
        let mut weights = [0.0; 12];
        for (i, weight) in weights[..len].iter_mut().enumerate() {
            let t = PI * ((start + i) as f64 + 0.5 - center as f64) * 0.5;
            *weight = (t.sin() / t) * ((t / 3.0).sin() / (t / 3.0));
        }
        let scale = f64::from(1 << BITS) / weights.iter().sum::<f64>();
        Self {
            start,
            len,
            weights: weights.map(|w| (w * scale).round() as i32),
        }
    }

    fn taps(&self) -> impl Iterator<Item = (usize, i32)> {
        (self.start..).zip(self.weights[..self.len].iter().copied())
    }
}
