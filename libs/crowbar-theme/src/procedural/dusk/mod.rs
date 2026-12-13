// SPDX-License-Identifier: MIT

mod clear_channel;
mod district;
mod drawing;
mod hillside_local;
mod lilac_exchange;
mod rain_delay;
mod ridge;
mod river;
mod rooftop_choir;
mod sky;

use super::{
    Frame, Painter,
    bloom::bloom,
    color::{Rgb, bell, clamp, ramp, rgb},
    field::{Study, filled, resample},
    random::Random,
    shape,
};
use drawing::Drawing;

const WIDTH: f32 = 2560.0;
const HEIGHT: f32 = 1440.0;
type Pixel = [u8; 4];

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "lilac-exchange.webp" => Some(lilac_exchange::paint),
        "hillside-local.webp" => Some(hillside_local::paint),
        "rain-delay.webp" => Some(rain_delay::paint),
        "rooftop-choir.webp" => Some(rooftop_choir::paint),
        "clear-channel.webp" => Some(clear_channel::paint),
        _ => None,
    }
}

fn interpolate(grid: &[f64], x: f64) -> f64 {
    let pos = x / f64::from(WIDTH) * (grid.len() - 1) as f64;
    let i = (pos as usize).min(grid.len() - 2);
    grid[i] + (grid[i + 1] - grid[i]) * (pos - i as f64)
}

fn hex(color: u32) -> Rgb {
    let [_, r, g, b] = color.to_be_bytes();
    rgb(r, g, b)
}

fn glow(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    (-(((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2))).exp()
}

fn background(
    frame: &Frame<'_>,
    stops: [(f32, u32); 4],
    mut paint: impl FnMut(usize, f32, Rgb, &mut [Pixel]) -> Option<()>,
) -> Option<Vec<u8>> {
    let mut pixels = frame.output()?;
    let stops = stops.map(|(y, color)| (y, hex(color)));
    for row in 0..frame.height {
        frame.check()?;
        let y = frame.y(row) * HEIGHT - 0.5;
        let start = pixels.len();
        pixels.resize(start + frame.width * 4, 0);
        paint(row, y, ramp(y, &stops), pixels[start..].as_chunks_mut::<4>().0)?;
    }
    Some(pixels)
}

fn shade(frame: &Frame<'_>, pixels: &mut [Pixel], paint: impl Fn(f32, f32, Rgb) -> Rgb) -> Option<()> {
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let y = frame.y(row) * HEIGHT - 0.5;
        for (col, pixel) in line.iter_mut().enumerate() {
            *pixel = paint(frame.x(col) * WIDTH - 0.5, y, Rgb::read(pixel)).pixel(0.0);
        }
    }
    Some(())
}

fn filter(frame: &Frame<'_>, pixels: &mut [Pixel], radius: f32, lights: Option<f32>) -> Option<()> {
    let mut mask = frame.plane(0)?;
    for c in 0..3 {
        for (src, dst) in pixels.chunks_exact(frame.width).zip(mask.chunks_exact_mut(frame.width)) {
            frame.check()?;
            for (pixel, value) in src.iter().zip(dst) {
                *value = pixel[c];
            }
        }
        if lights.is_some() {
            bloom(frame, &mut mask, 6.0 / HEIGHT)?;
            for (src, dst) in pixels.chunks_exact(frame.width).zip(mask.chunks_exact_mut(frame.width)) {
                frame.check()?;
                for (pixel, value) in src.iter().zip(dst) {
                    *value = pixel[c].saturating_sub(*value).saturating_sub(38).saturating_mul(2);
                }
            }
        }
        bloom(frame, &mut mask, radius / HEIGHT)?;
        for (dst, src) in pixels.chunks_exact_mut(frame.width).zip(mask.chunks_exact(frame.width)) {
            frame.check()?;
            for (pixel, &value) in dst.iter_mut().zip(src) {
                pixel[c] = lights.map_or(value, |power| {
                    (f32::from(pixel[c]) + f32::from(value) * power + 0.5) as u8
                });
            }
        }
    }
    Some(())
}

fn finish(frame: &Frame<'_>, mut study: Study<'_>, mut pixels: Vec<u8>) -> Option<Vec<u8>> {
    for line in pixels.chunks_exact_mut(frame.width * 4) {
        frame.check()?;
        for pixel in line.as_chunks_mut::<4>().0 {
            let grain = (study.rng.normal64() * 1.7) as f32;
            for channel in &mut pixel[..3] {
                *channel = (f32::from(*channel) + grain + 0.5) as u8;
            }
        }
    }
    Some(pixels)
}
