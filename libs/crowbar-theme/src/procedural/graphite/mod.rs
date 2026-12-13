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

fn draw(frame: &Frame<'_>, mut rng: Random, shade: impl Fn(Pixel) -> [u8; 4]) -> Option<Vec<u8>> {
    let mut pixels = frame.output()?;
    let pitch = WIDTH as f32 / frame.full_width;
    for row in 0..frame.height {
        frame.check()?;
        let y = frame.y(row) * HEIGHT as f32;
        for col in 0..frame.width {
            let p = Pixel {
                col,
                row,
                x: frame.x(col) * WIDTH as f32,
                y,
                pitch,
                grain: rng.normal(),
            };
            pixels.extend_from_slice(&shade(p));
        }
    }
    Some(pixels)
}

fn glow(distance: f32, width: f32) -> f32 {
    bell(distance / width)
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
