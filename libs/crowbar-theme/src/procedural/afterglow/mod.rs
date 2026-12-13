// SPDX-License-Identifier: MIT

mod dry_river;
mod fold;
mod last_light;
mod ridge;
mod salt;
mod sky;
mod vesper;

use super::{
    ASPECT, Frame, Painter,
    color::{Rgb, bell, clamp, ramp, rgb},
    field::{Field, Study, filled},
};

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "last-light.webp" => Some(last_light::paint),
        "dry-river.webp" => Some(dry_river::paint),
        "fold.webp" => Some(fold::paint),
        "salt.webp" => Some(salt::paint),
        "vesper.webp" => Some(vesper::paint),
        _ => None,
    }
}

fn hex(color: u32) -> Rgb {
    let [_, r, g, b] = color.to_be_bytes();
    rgb(r, g, b)
}

fn columns<T>(frame: &Frame<'_>, sample: impl Fn(f32) -> T) -> Option<Vec<T>> {
    let mut values = Vec::new();
    values.try_reserve_exact(frame.width).ok()?;
    for col in 0..frame.width {
        if col % 1024 == 0 {
            frame.check()?;
        }
        values.push(sample(frame.x(col)));
    }
    Some(values)
}

fn draw(
    frame: &Frame<'_>,
    mut study: Study<'_>,
    mut shade: impl FnMut(usize, f32, &mut [Rgb]) -> Option<()>,
) -> Option<Vec<u8>> {
    let mut pixels = frame.output()?;
    let mut line = filled(frame.width, Rgb::default())?;
    for row in 0..frame.height {
        frame.check()?;
        shade(row, frame.y(row), &mut line)?;
        for &color in &line {
            let grain = rgb(1, 1, 1) * (study.rng.normal() * 1.74);
            pixels.extend_from_slice(&(color + grain).pixel(0.0));
        }
    }
    Some(pixels)
}
