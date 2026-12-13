// SPDX-License-Identifier: MIT

use super::super::{color::unit, relief};
use super::{Frame, HEIGHT, Rgb, Study, clamp, finish, glow, hex, noise, ramp, soften, x, y};

fn terrain(x: f32, y: f32, roughness: f32) -> f32 {
    let u = (x - 1280.0) / 835.0;
    let v = (y - 725.0) / 835.0;
    let s = u + 0.21 * (4.0 * v + u).cos() - 0.17 * (5.0 * v - 1.25 * u).sin();
    0.386 * u + v - 0.21 * (4.0 * s + 0.9 * v).sin() + 0.106 * (8.0 * s - 2.0 * v).cos() + 0.031 * roughness
}

fn shelf(height: f32, scale: f32, sun: f32) -> Rgb {
    const SPACING: f32 = 0.074;
    let level = (height / SPACING).floor();
    let offset = height.rem_euclid(SPACING);
    let lower = offset / scale;
    let upper = (SPACING - offset) / scale;
    let (color, reflection) = if level < 0.0 {
        (ramp(1.0 + level / 17.0, &[0x09101d, 0x1b2f44, 0x415a70]), 0.39)
    } else {
        (ramp(level / 12.0, &[0x11354d, 0x081a30, 0x060d19]), 0.12)
    };
    let shadow = (0.66 + 0.18 * sun) * (-lower / 8.0).exp();
    let bevel = (-upper / 1.9).exp() * (0.43 + 0.36 * sun);
    (color * (1.0 - shadow)).mix(hex(0xd8e5ec), bevel * reflection)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let pad_x = usize::from(frame.full_width >= frame.width as f32 + 2.0);
    let pad_y = usize::from(frame.full_height >= frame.height as f32 + 2.0);
    let bounds = Frame {
        width: frame.width + 2 * pad_x,
        height: frame.height + 2 * pad_y,
        ..*frame
    };
    let mut study = Study::new(&bounds, 946);
    let mut roughness = noise(&mut study, 9, 6, 4)?;
    let mut pixels = frame.plane([0; 4])?;
    let mut edges = frame.plane(0.0)?;
    relief::shade(
        &bounds,
        |row, line| {
            let y = y(&bounds, row);
            let roughness = roughness.row(row)?;
            for (col, sample) in line.iter_mut().enumerate() {
                let height = terrain(x(&bounds, col), y, roughness[col]);
                sample.height = height;
                sample.material = height;
            }
            Some(())
        },
        |row, col, height, dx, dy| {
            if !(pad_x..frame.width + pad_x).contains(&col) || !(pad_y..frame.height + pad_y).contains(&row) {
                return;
            }
            let gx = dx / HEIGHT;
            let gy = dy / HEIGHT;
            let scale = gx.hypot(gy).max(0.00045);
            let sun = (0.62 * gx + 0.78 * gy) / scale;
            let i = (row - pad_y) * frame.width + col - pad_x;
            edges[i] = height / scale;
            pixels[i] = shelf(height, scale, sun).layer(clamp(sun));
        },
    )?;
    soften(frame, &mut pixels, 0.67)?;
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let y = y(frame, row);
        for (col, pixel) in line.iter_mut().enumerate() {
            let edge = edges[row * frame.width + col];
            let bloom = (-edge.abs() / 29.0).exp() * glow(x(frame, col), y, 1260.0, 758.0, 1141.0, 556.0);
            let color = Rgb::read(pixel)
                .mix(hex(0x49d7e8), 0.34 * bloom)
                .mix(hex(0x49d7e8), clamp((4.5 - edge.abs()) * 0.84))
                .mix(hex(0xd8e5ec), clamp(2.0 - (edge + 3.0).abs()) * unit(pixel[3]));
            *pixel = finish(color, &mut study.rng);
        }
    }
    Some(pixels.into_flattened())
}
