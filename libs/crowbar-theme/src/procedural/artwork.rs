// SPDX-License-Identifier: MIT

mod fields;
mod forms;
mod horizons;

use super::{
    ASPECT, Frame,
    color::{Rgb, clamp, rgb, smooth},
    random::Random,
};
use crate::{
    artwork::{Composition, Generator, Level, Recipe},
    wallpaper,
};

impl Recipe {
    /// Render one opaque, centered cover crop on a worker. Limits match a desktop
    /// wallpaper. Cancellation and allocation failure both return no frame.
    pub fn render(&self, width: u32, height: u32, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        if width > wallpaper::MAX_EDGE
            || height > wallpaper::MAX_EDGE
            || u64::from(width) * u64::from(height) > wallpaper::MAX_PIXELS
        {
            return None;
        }
        let frame = Frame::new(width, height, cancelled)?;
        let mut pixels = frame.output()?;
        let study = Study::new(self, frame.full_height);
        let generator = self.settings.generator;
        let columns = study.columns(&frame, generator)?;
        for row in 0..frame.height {
            frame.check()?;
            let y = frame.y(row);
            let relative = y - study.horizon;
            let edge = 0.68 + 0.32 * smooth(0., 0.18, y.min(1. - y));
            for (col, column) in columns.iter().enumerate() {
                let x = column.x;
                let grain = random(study.seed, col as i32, row as i32) - 0.5;
                let paint = match generator {
                    Generator::Gradient => fields::gradient(&study, x, relative),
                    Generator::Geometry => forms::geometry(&study, x, relative),
                    Generator::Contours => fields::contours(&study, x, relative),
                    Generator::Landscape => horizons::landscape(&study, column, y),
                    Generator::Grain => fields::grain(&study, x, relative, grain),
                    Generator::Waves => horizons::waves(&study, column, y),
                    Generator::Patterns => forms::patterns(&study, x, relative),
                };
                let color = study.paper.mix(paint, study.strength * edge);
                pixels.extend_from_slice(&color.pixel(grain * 1.35));
            }
        }
        frame.check()?;
        Some(pixels)
    }
}

struct Study {
    seed: u32,
    anchor: f32,
    horizon: f32,
    phase: f32,
    tilt: f32,
    size: f32,
    strength: f32,
    detail: usize,
    pixel: f32,
    paper: Rgb,
    ink: Rgb,
    light: Rgb,
    accent: Rgb,
    sky: Rgb,
    plum: Rgb,
    gold: Rgb,
}

struct Column {
    x: f32,
    lines: [f32; 7],
}

impl Study {
    fn new(recipe: &Recipe, height: f32) -> Self {
        let settings = recipe.settings;
        let inks = recipe.colors;
        let swatch = |c: crate::color::Rgb| {
            let (r, g, b) = crate::rgb_components(c.rgb());
            rgb(r, g, b)
        };
        let mut rng = Random::new(settings.seed);
        let placement = match settings.composition {
            Composition::Left => 0.28,
            Composition::Center => 0.5,
            Composition::Right => 0.72,
        };
        let paper = swatch(inks.canvas);
        let ink = swatch(inks.text);
        let accent = swatch(inks.accent);
        Self {
            seed: settings.seed,
            anchor: placement + 0.08 * (rng.fraction() - 0.5),
            horizon: 0.33 + 0.16 * rng.fraction(),
            phase: rng.fraction(),
            tilt: 0.85 * (rng.fraction() - 0.5),
            size: 0.82 + 0.36 * rng.fraction(),
            strength: match settings.contrast {
                Level::Low => 0.52,
                Level::Medium => 0.87,
                Level::High => 1.17,
            },
            detail: match settings.complexity {
                Level::Low => 0,
                Level::Medium => 1,
                Level::High => 2,
            },
            pixel: height.recip(),
            paper,
            ink,
            light: if crate::relative_luminance(inks.canvas.rgb()) > crate::relative_luminance(inks.text.rgb()) {
                paper
            } else {
                ink
            },
            accent,
            sky: swatch(inks.blue).mix(accent, 0.19),
            plum: swatch(inks.magenta).mix(accent, 0.12),
            gold: swatch(inks.gold),
        }
    }

    fn columns(&self, frame: &Frame<'_>, generator: Generator) -> Option<Vec<Column>> {
        let mut columns = Vec::new();
        columns.try_reserve_exact(frame.width).ok()?;
        for col in 0..frame.width {
            if col.is_multiple_of(128) {
                frame.check()?;
            }
            let x = (frame.x(col) - self.anchor) * ASPECT;
            let lines = match generator {
                Generator::Landscape => horizons::ridges(self, x),
                Generator::Waves => horizons::crests(self, x),
                _ => [0.; 7],
            };
            columns.push(Column { x, lines });
        }
        Some(columns)
    }

    fn cover(&self, distance: f32) -> f32 {
        smooth(self.pixel * 0.65, -self.pixel * 0.65, distance)
    }

    fn keyline(&self, distance: f32, width: f32) -> f32 {
        self.cover(distance.abs() - width * 0.5) * clamp(width / self.pixel)
    }
}

fn random(seed: u32, x: i32, y: i32) -> f32 {
    let mut n = seed ^ (x as u32).wrapping_mul(0x1f123bb5) ^ (y as u32).wrapping_mul(0x5f356495);
    n = (n ^ n >> 16).wrapping_mul(0x7feb352d);
    n = (n ^ n >> 15).wrapping_mul(0x846ca68b);
    ((n ^ n >> 16) >> 8) as f32 / 16_777_216.
}

fn noise(seed: u32, x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let u = smooth(0., 1., x - x.floor());
    let v = smooth(0., 1., y - y.floor());
    let row = |j| (1. - u) * random(seed, ix, j) + u * random(seed, ix + 1, j);
    (1. - v) * row(iy) + v * row(iy + 1) - 0.5
}

fn wave(turns: f32) -> f32 {
    let t = turns - turns.floor();
    let x = 1. - 4. * (t - 0.5).abs();
    x * (1.5707288 + x * x * (-0.6459637 + x * x * (0.07968198 - 0.0044471 * x * x)))
}

fn falloff(x: f32, y: f32) -> f32 {
    let r = 1. + x * x + y * y;
    1. / (r * r)
}
