// SPDX-License-Identifier: MIT

mod branches;
mod cloudbreak;
mod forest;
mod heartwood;
mod hemlock;
mod mask;
mod stillwater;
mod tributary;

use super::{
    ASPECT, Frame, Painter,
    color::{Rgb, bell, clamp, rgb},
    field::{Field, Study},
    random::Random,
};

const WIDTH: f32 = 2560.0;
const HEIGHT: f32 = 1440.0;

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "cloudbreak.webp" => Some(cloudbreak::paint),
        "heartwood.webp" => Some(heartwood::paint),
        "hemlock.webp" => Some(hemlock::paint),
        "stillwater.webp" => Some(stillwater::paint),
        "tributary.webp" => Some(tributary::paint),
        _ => None,
    }
}

fn field<'a>(study: &mut Study<'a>, columns: usize, rows: usize, layers: usize, decay: f64) -> Option<Field<'a>> {
    study.noise(rows, layers, decay, f64::from(ASPECT) * rows as f64 / columns as f64)
}

fn x(frame: &Frame<'_>, col: usize) -> f32 {
    frame.x(col) * WIDTH - 0.5
}

fn y(frame: &Frame<'_>, row: usize) -> f32 {
    frame.y(row) * HEIGHT - 0.5
}

fn glow(x: f32, y: f32, cx: f32, cy: f32, width: f32, height: f32) -> f32 {
    bell((x - cx) / width) * bell((y - cy) / height)
}

fn ink(hex: u32) -> Rgb {
    let [_, r, g, b] = hex.to_be_bytes();
    rgb(r, g, b)
}

fn grain(color: Rgb, rng: &mut Random) -> [u8; 4] {
    (color + rgb(1, 1, 1) * (1.1 * rng.normal())).pixel(0.0)
}

fn filled<T: Copy>(length: usize, value: T) -> Option<Vec<T>> {
    let mut values = Vec::new();
    values.try_reserve_exact(length).ok()?;
    values.resize(length, value);
    Some(values)
}
