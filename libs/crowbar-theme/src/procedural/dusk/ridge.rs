// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Pixel, Random, Rgb, WIDTH, clamp, filled, hex, interpolate, resample};

pub(super) struct Ridge {
    pub(super) crest: Vec<f32>,
    fog: Vec<f32>,
    red: (f32, f32),
}

impl Ridge {
    pub(super) fn red_at(&self, x: usize, y: f32) -> Option<f32> {
        let (tone, haze) = self.red;
        (y >= self.crest[x]).then(|| tone + (haze - tone) * clamp((y - self.fog[x]) / 270.0))
    }
}

fn profiles(frame: &Frame<'_>, rng: &mut Random, heights: &[f64], roughness: f64) -> Option<(Vec<f32>, Vec<f32>)> {
    let positions = (0..WIDTH as usize)
        .map(|x| x as f64)
        .chain((0..frame.width).map(|col| f64::from((frame.x(col) * WIDTH - 0.5).max(0.0))));
    let mut profile = filled(positions.clone().count(), 0.0)?;
    for (height, x) in profile.iter_mut().zip(positions.clone()) {
        *height = interpolate(heights, x);
    }
    let mut grid = [0.0; 1024];
    for step in 0..7 {
        let detail = &mut grid[..16 << step];
        for point in &mut *detail {
            *point = rng.normal64();
        }
        let amplitude = roughness * 0.56_f64.powi(step);
        for (i, (height, x)) in profile.iter_mut().zip(positions.clone()).enumerate() {
            if i % 1024 == 0 {
                frame.check()?;
            }
            *height += interpolate(detail, x) * amplitude;
        }
    }
    let mut source = filled(WIDTH as usize, 0.0)?;
    let mut visible = filled(frame.width, 0.0)?;
    for (dst, height) in source.iter_mut().chain(&mut visible).zip(profile) {
        *dst = height as f32;
    }
    Some((source, visible))
}

pub(super) fn ridge(
    frame: &Frame<'_>,
    rng: &mut Random,
    pixels: &mut [Pixel],
    heights: &[f64],
    [tone, haze]: [u32; 2],
    roughness: f64,
    light: impl Fn(f32, f32, Rgb) -> Rgb,
) -> Option<Ridge> {
    let (source, profile) = profiles(frame, rng, heights, roughness)?;
    let horizon = resample(frame, &source, 12, 12.0)?;
    let fog = resample(frame, &horizon, frame.width, frame.full_width)?;
    let top = profile.iter().copied().fold(f32::INFINITY, f32::min);
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let y = frame.y(row) * HEIGHT - 0.5;
        if y < top {
            continue;
        }
        for (col, p) in line.iter_mut().enumerate() {
            if y >= profile[col] {
                let bank = hex(tone).mix(hex(haze), clamp((y - fog[col]) / 270.0));
                *p = light(frame.x(col) * WIDTH - 0.5, y, bank).pixel(0.0);
            }
        }
    }
    Some(Ridge {
        crest: source,
        fog: resample(frame, &horizon, WIDTH as usize, WIDTH)?,
        red: ((tone >> 16) as f32, (haze >> 16) as f32),
    })
}
