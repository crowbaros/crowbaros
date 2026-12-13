// SPDX-License-Identifier: MIT

use super::{Channels, Frame, HEIGHT, WIDTH, clamp};
use crate::procedural::{evergreen::filled, random::Random};

fn below(rng: &mut Random, upper: u32) -> usize {
    let threshold = upper.wrapping_neg() % upper;
    loop {
        let product = u64::from(rng.half()) * u64::from(upper);
        if product as u32 >= threshold {
            return (product >> 32) as usize;
        }
    }
}

fn jitter(grid: &[f32], stride: usize, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (stride - 1) as f32);
    let y = y.clamp(0.0, (stride - 1) as f32);
    let row = |i: usize| {
        let line = &grid[i * stride..(i + 1) * stride];
        let a = line[x as usize];
        let b = line[(x as usize + 1).min(stride - 1)];
        a + (b - a) * x.fract()
    };
    let a = row(y as usize);
    let b = row((y as usize + 1).min(stride - 1));
    a + (b - a) * y.fract()
}

struct Crown {
    heights: Vec<f32>,
    radius: i32,
}

impl Crown {
    fn new(frame: &Frame<'_>, rng: &mut Random, size: usize) -> Option<Self> {
        let spokes = (8 + below(rng, 7)) as f64;
        let phase = rng.uniform() * 6.0;
        let side = 2 * size + 1;
        let mut noise = filled(side * side, 0.0)?;
        for n in &mut noise {
            *n = rng.normal();
        }
        let scale = frame.full_height / HEIGHT;
        let radius = (size as f32 * scale) as i32;
        let extent = (2 * radius + 1) as usize;
        let mut heights = Vec::new();
        heights.try_reserve_exact(extent * extent).ok()?;
        for row in -radius..=radius {
            frame.check()?;
            let y = row as f32 / scale;
            for col in -radius..=radius {
                let x = col as f32 / scale;
                let angle = y.atan2(x);
                let distance = y.hypot(x);
                let roughness = jitter(&noise, side, x + size as f32, y + size as f32);
                let boughs = 0.1 * (spokes * f64::from(angle) + phase).sin()
                    + f64::from(0.06 * (17.0 * angle + distance).cos())
                    + f64::from(0.052 * roughness);
                let z = size as f64 - f64::from(distance) * (1.22 + boughs);
                heights.push(z.max(0.0) as f32);
            }
        }
        Some(Self { heights, radius })
    }

    fn plant(&self, frame: &Frame<'_>, heights: &mut [f32], channels: &Channels<'_>, x: usize, y: usize) -> Option<()> {
        let center = |position: usize, extent: f32, full: f32, visible: usize| {
            let pixel = (position as f64 + 0.5) * f64::from(full) / f64::from(extent);
            (pixel - (f64::from(full) - visible as f64) * 0.5).floor() as i32
        };
        let left = center(x, WIDTH, frame.full_width, frame.width) - self.radius;
        let top = center(y, HEIGHT, frame.full_height, frame.height) - self.radius;
        let side = self.radius * 2 + 1;
        let x0 = left.max(0);
        let x1 = (left + side).min(frame.width as i32);
        let y0 = top.max(0);
        let y1 = (top + side).min(frame.height as i32);
        if x0 >= x1 || y0 >= y1 || channels.bank(x, y) < 7.0 {
            return Some(());
        }
        let len = (x1 - x0) as usize;
        for row in y0..y1 {
            if row % 32 == 0 {
                frame.check()?;
            }
            let i = ((row - top) * side + x0 - left) as usize;
            let j = row as usize * frame.width + x0 as usize;
            for (z, &h) in heights[j..j + len].iter_mut().zip(&self.heights[i..i + len]) {
                *z = z.max(h);
            }
        }
        Some(())
    }
}

pub(super) fn grow(frame: &Frame<'_>, rng: &mut Random, channels: &Channels<'_>) -> Option<Vec<f32>> {
    let mut heights = frame.plane(0.0_f32)?;
    for size in (11..36).step_by(2) {
        for _ in 0..8 {
            frame.check()?;
            let crown = Crown::new(frame, rng, size)?;
            for _ in 0..112 {
                frame.check()?;
                let x = below(rng, WIDTH as u32);
                let y = below(rng, HEIGHT as u32);
                crown.plant(frame, &mut heights, channels, x, y)?;
            }
        }
    }
    Some(heights)
}

pub(super) struct Canopy {
    heights: Vec<f32>,
    width: usize,
    height: usize,
    padding: (usize, usize),
    scale: f32,
    samples: [(usize, usize, f32); 8],
}

impl Canopy {
    pub(super) fn bounds<'a>(frame: &Frame<'a>) -> Frame<'a> {
        let scale = frame.full_height / HEIGHT;
        let extra = |full: f32, length: usize, margin: f32| {
            2 * (((full - length as f32) * 0.5) as usize).min((margin * scale).ceil() as usize)
        };
        Frame {
            width: frame.width + extra(frame.full_width, frame.width, 22.0),
            height: frame.height + extra(frame.full_height, frame.height, 44.0),
            ..*frame
        }
    }

    pub(super) fn new(frame: &Frame<'_>, bounds: &Frame<'_>, heights: Vec<f32>) -> Self {
        let scale = frame.full_height / HEIGHT;
        let samples = [2_u32, 4, 7, 11, 16, 24, 32, 44].map(|step| {
            let dx = (step.div_ceil(2) as f32 * scale).round() as usize;
            let dy = (step as f32 * scale).round() as usize;
            (dx, dy, step as f32 * 0.37)
        });
        Self {
            heights,
            width: bounds.width,
            height: bounds.height,
            padding: ((bounds.width - frame.width) / 2, (bounds.height - frame.height) / 2),
            scale,
            samples,
        }
    }

    pub(super) fn light(&self, col: usize, row: usize) -> (f32, f32) {
        let x = col + self.padding.0;
        let y = row + self.padding.1;
        let z = |x: usize, y: usize| self.heights[y * self.width + x];
        let height = z(x, y);
        let span = (self.scale.round() as usize).max(1);
        let (left, right) = (x.saturating_sub(span), (x + span).min(self.width - 1));
        let (top, bottom) = (y.saturating_sub(span), (y + span).min(self.height - 1));
        let dx = (z(right, y) - z(left, y)) * self.scale / (right - left).max(1) as f32;
        let dy = (z(x, bottom) - z(x, top)) * self.scale / (bottom - top).max(1) as f32;
        let mut shade = 0.0_f32;
        for &(ox, oy, falloff) in &self.samples {
            if x >= ox && y >= oy {
                shade = shade.max(z(x - ox, y - oy) - height - falloff);
            }
        }
        let sun = clamp(0.31 + dy * 0.37 + dx * 0.22) * (-shade / 3.0).exp();
        (height, sun)
    }
}
