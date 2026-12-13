// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Pixel, Random, WIDTH, clamp, filled, hex, interpolate, resample};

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
    tone: u32,
    haze: u32,
    roughness: f64,
) -> Option<()> {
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
                *p = hex(tone).mix(hex(haze), clamp((y - fog[col]) / 270.0)).pixel(0.0);
            }
        }
    }
    Some(())
}
