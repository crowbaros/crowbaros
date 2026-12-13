// SPDX-License-Identifier: MIT

mod drift;
mod facets;
mod first_light;
mod frostline;
mod pressure;
mod soundings;
mod terrain;

use super::{
    Frame, Painter,
    color::{Rgb, clamp, rgb},
    field::{Field, Study},
    random::Random,
};

const WIDTH: f32 = 2560.0;
const HEIGHT: f32 = 1440.0;

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "soundings.webp" => Some(soundings::paint),
        "first-light.webp" => Some(first_light::paint),
        "pressure.webp" => Some(pressure::paint),
        "drift.webp" => Some(drift::paint),
        "frostline.webp" => Some(frostline::paint),
        _ => None,
    }
}

fn x(frame: &Frame<'_>, col: usize) -> f32 {
    frame.x(col) * WIDTH - 0.5
}

fn y(frame: &Frame<'_>, row: usize) -> f32 {
    frame.y(row) * HEIGHT - 0.5
}

fn noise<'a>(study: &mut Study<'a>, cols: usize, rows: usize, octaves: usize) -> Option<Field<'a>> {
    study.field(layers(cols, rows, octaves))
}

fn layers(cols: usize, rows: usize, octaves: usize) -> impl Iterator<Item = (usize, usize, f32)> {
    (0..octaves).map(move |i| (cols << i, rows << i, 0.54_f64.powi(i as i32) as f32))
}

fn hex(color: u32) -> Rgb {
    let [_, r, g, b] = color.to_be_bytes();
    rgb(r, g, b)
}

fn ramp(t: f32, colors: &[u32]) -> Rgb {
    let at = clamp(t) * (colors.len() - 1) as f32;
    let i = (at as usize).min(colors.len() - 2);
    hex(colors[i]).mix(hex(colors[i + 1]), at - i as f32)
}

fn glow(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let dx = (x - cx) / rx;
    let dy = (y - cy) / ry;
    (-dx * dx - dy * dy).exp()
}

fn finish(color: Rgb, rng: &mut Random) -> [u8; 4] {
    (color + rgb(1, 1, 1) * (rng.normal() * 1.28)).pixel(0.0)
}

fn soften(frame: &Frame<'_>, pixels: &mut [[u8; 4]], radius: f32) -> Option<()> {
    let mut mask = frame.plane(0)?;
    for channel in 0..3 {
        for (line, values) in pixels.chunks_exact(frame.width).zip(mask.chunks_exact_mut(frame.width)) {
            frame.check()?;
            for (pixel, value) in line.iter().zip(values) {
                *value = pixel[channel];
            }
        }
        super::bloom::bloom(frame, &mut mask, radius / HEIGHT)?;
        for (line, values) in pixels.chunks_exact_mut(frame.width).zip(mask.chunks_exact(frame.width)) {
            frame.check()?;
            for (pixel, &value) in line.iter_mut().zip(values) {
                pixel[channel] = value;
            }
        }
    }
    Some(())
}
