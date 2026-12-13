// SPDX-License-Identifier: MIT

mod ink;
mod inlay;
mod paper_skiff;
mod slip;
mod steep;
mod sunlit_clay;

use super::{
    Frame, Painter,
    color::{Rgb, bell, clamp, rgb, smooth},
    random::Random,
};

const WIDTH: f32 = 2560.0;
const HEIGHT: f32 = 1440.0;

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "sunlit-clay.webp" => Some(sunlit_clay::paint),
        "paper-skiff.webp" => Some(paper_skiff::paint),
        "slip.webp" => Some(slip::paint),
        "steep.webp" => Some(steep::paint),
        "inlay.webp" => Some(inlay::paint),
        _ => None,
    }
}

fn hex(color: u32) -> Rgb {
    let [_, r, g, b] = color.to_be_bytes();
    rgb(r, g, b)
}

fn gray(value: f32) -> Rgb {
    rgb(1, 1, 1) * value
}

fn ease(t: f32) -> f32 {
    smooth(0.0, 1.0, t)
}

fn band(t: f32, start: f32, end: f32, softness: f32) -> f32 {
    ease((t - start) / softness + 0.5) * ease((end - t) / softness + 0.5)
}

struct Wash {
    cols: usize,
    rows: usize,
    grid: Vec<f32>,
}

impl Wash {
    fn new(frame: &Frame<'_>, rng: &mut Random, cols: usize, rows: usize) -> Option<Self> {
        frame.check()?;
        let mut grid = Vec::new();
        grid.try_reserve_exact((cols + 1) * (rows + 1)).ok()?;
        for _ in 0..=rows {
            frame.check()?;
            grid.extend((0..=cols).map(|_| rng.normal()));
        }
        Some(Self { cols, rows, grid })
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let x = x * (self.cols as f32 / WIDTH);
        let y = y * (self.rows as f32 / HEIGHT);
        let col = (x as usize).min(self.cols - 1);
        let row = (y as usize).min(self.rows - 1);
        let t = ease(x - col as f32);
        let sample = |i: usize| {
            let a = self.grid[i];
            a + (self.grid[i + 1] - a) * t
        };
        let index = row * (self.cols + 1) + col;
        let a = sample(index);
        a + (sample(index + self.cols + 1) - a) * ease(y - row as f32)
    }
}

fn draw(frame: &Frame<'_>, mut rng: Random, shade: impl Fn(usize, usize, f32, f32) -> Rgb) -> Option<Vec<u8>> {
    let mut pixels = frame.output()?;
    for _ in 0..frame.height {
        frame.check()?;
        for _ in 0..frame.width {
            pixels.extend_from_slice(&rng.normal().to_ne_bytes());
        }
    }
    let paper = Wash::new(frame, &mut rng, 835, 470)?;
    for (row, line) in pixels.chunks_exact_mut(frame.width * 4).enumerate() {
        frame.check()?;
        let y = frame.y(row) * HEIGHT;
        for (col, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = frame.x(col) * WIDTH;
            let noise = 1.85 * f32::from_ne_bytes(*pixel) + 0.8 * paper.at(x, y);
            *pixel = (shade(col, row, x, y) + gray(noise)).pixel(0.0);
        }
    }
    Some(pixels)
}

fn uniform(rng: &mut Random, min: f64, max: f64) -> f64 {
    min + (max - min) * rng.uniform()
}

fn index(rng: &mut Random, count: u32) -> Option<usize> {
    let threshold = count.wrapping_neg().checked_rem(count)?;
    for _ in 0..32 {
        let value = u64::from(rng.half()) * u64::from(count);
        if value as u32 >= threshold {
            return Some((value >> 32) as usize);
        }
    }
    None
}
