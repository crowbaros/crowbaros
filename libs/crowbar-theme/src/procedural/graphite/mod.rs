// SPDX-License-Identifier: MIT

mod fold;
mod index;
mod lathe;
mod lightwell;
mod quarry;

use super::{
    Frame, Painter,
    color::{bell, ramp, rgb, smooth},
    random::Random,
};

const WIDTH: usize = 3200;
const HEIGHT: usize = 1800;

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "lightwell.webp" => Some(lightwell::paint),
        "quarry.webp" => Some(quarry::paint),
        "lathe.webp" => Some(lathe::paint),
        "fold.webp" => Some(fold::paint),
        "index.webp" => Some(index::paint),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Pixel {
    col: usize,
    row: usize,
    x: f32,
    y: f32,
    pitch: f32,
    texture: f32,
    grain: f32,
}

impl Pixel {
    fn edge(self, distance: f32) -> f32 {
        smooth(-0.5 * self.pitch, 0.5 * self.pitch, distance)
    }

    fn silver(self, light: f32) -> [u8; 4] {
        ramp(
            light + 1.25 * self.grain,
            &[
                (0.0, rgb(4, 5, 7)),
                (20.0, rgb(17, 20, 24)),
                (68.0, rgb(63, 69, 74)),
                (150.0, rgb(147, 151, 154)),
                (228.0, rgb(231, 229, 223)),
                (255.0, rgb(255, 254, 249)),
            ],
        )
        .pixel(0.0)
    }
}

struct Texture(Vec<[u8; 4]>);

impl Texture {
    fn new(frame: &Frame<'_>, rng: &mut Random, width: usize, height: usize) -> Option<Self> {
        frame.check()?;
        let size = frame.width * frame.height;
        let mut samples = Vec::new();
        samples.try_reserve_exact(size).ok()?;
        for row in 0..height + 2 {
            frame.check()?;
            for col in 0..width + 2 {
                let noise = rng.normal();
                if row < height && col < width && samples.len() < size {
                    samples.push(noise.to_ne_bytes());
                }
            }
        }
        Some(Self(samples))
    }

    fn fill(mut self, frame: &Frame<'_>, rng: &mut Random) -> Option<Vec<[u8; 4]>> {
        let size = frame.width * frame.height;
        while self.0.len() < size {
            frame.check()?;
            let count = (size - self.0.len()).min(frame.width);
            self.0.extend((0..count).map(|_| rng.normal().to_ne_bytes()));
        }
        Some(self.0)
    }
}

fn draw(
    frame: &Frame<'_>,
    mut rng: Random,
    texture: Option<Texture>,
    shade: impl Fn(Pixel) -> [u8; 4],
) -> Option<Vec<u8>> {
    let mut pixels = match texture {
        Some(samples) => samples.fill(frame, &mut rng)?,
        None => frame.plane([0; 4])?,
    };
    let pitch = WIDTH as f32 / frame.full_width;
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let y = frame.y(row) * HEIGHT as f32;
        for (col, pixel) in line.iter_mut().enumerate() {
            let p = Pixel {
                col,
                row,
                x: frame.x(col) * WIDTH as f32,
                y,
                pitch,
                texture: f32::from_ne_bytes(*pixel),
                grain: rng.normal(),
            };
            *pixel = shade(p);
        }
    }
    Some(pixels.into_flattened())
}

fn glow(distance: f32, width: f32) -> f32 {
    let t = distance / width;
    if t.abs() > 11.0 { 0.0 } else { bell(t) }
}

fn blend(back: f32, front: f32, amount: f32) -> f32 {
    back + (front - back) * amount
}

struct Noise<const DX: usize, const DY: usize> {
    cols: usize,
    grid: Vec<f32>,
}

impl<const DX: usize, const DY: usize> Noise<DX, DY> {
    fn new(frame: &Frame<'_>, rng: &mut Random) -> Option<Self> {
        let cols = if DX == 1 { frame.width } else { WIDTH / DX } + 2;
        let rows = if DY == 1 { frame.height } else { HEIGHT / DY } + 2;
        frame.check()?;
        let mut grid = Vec::new();
        grid.try_reserve_exact(rows * cols).ok()?;
        for _ in 0..rows {
            frame.check()?;
            grid.extend((0..cols).map(|_| rng.normal()));
        }
        Some(Self { cols, grid })
    }

    fn at(&self, p: Pixel) -> f32 {
        let col = if DX == 1 { p.col } else { p.x as usize / DX };
        let row = if DY == 1 { p.row } else { p.y as usize / DY };
        let sample = |row| {
            let i = row * self.cols + col;
            if DX == 1 {
                self.grid[i]
            } else {
                let t = (p.x - (col * DX) as f32) / DX as f32;
                blend(self.grid[i], self.grid[i + 1], t)
            }
        };
        if DY == 1 {
            sample(row)
        } else {
            let t = (p.y - (row * DY) as f32) / DY as f32;
            blend(sample(row), sample(row + 1), t)
        }
    }
}
