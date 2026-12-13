// SPDX-License-Identifier: MIT

use super::{
    Frame, Rgb, Study, bell, clamp, draw, hex,
    ridge::{self, Ridge},
    sky::Sky,
};

struct Star {
    x: i32,
    y: i32,
    intensity: f32,
}

fn glow(dx: i32, dy: i32, scale: f32) -> f32 {
    let r2 = (dx * dx + dy * dy) as f32 / (scale * scale);
    (-r2 / 1.6).exp() + (-r2 / 15.0).exp() * 0.18
}

fn star_coverage(scale: f32) -> f32 {
    if scale >= 1.0 {
        return 1.0;
    }
    let total = |scale: f32| {
        let r = (5.0 * scale) as i32;
        let mut sum = 0.0;
        for dy in -r..=r {
            for dx in -r..=r {
                sum += glow(dx, dy, scale);
            }
        }
        sum
    };
    clamp(scale * scale * total(1.0) / total(scale))
}

fn stars(frame: &Frame<'_>, study: &mut Study<'_>) -> Option<Vec<Star>> {
    let coverage = star_coverage(frame.full_height / 1440.0);
    let mut stars = Vec::new();
    stars.try_reserve_exact(680).ok()?;
    for _ in 0..680 {
        frame.check()?;
        let sx = study.rng.uniform();
        let sy = study.rng.uniform();
        let strength = study.rng.uniform();
        if sy > 0.59 || (sx > 0.55 && sx < 0.71 && sy > 0.29 && sy < 0.52) {
            continue;
        }
        let i = (sx * 2560.0) as usize;
        let j = (sy * 1440.0) as usize;
        if !(6..=2554).contains(&i) || j < 6 {
            continue;
        }
        let (x, y) = frame.project(sx, sy);
        stars.push(Star {
            x: x.floor() as i32,
            y: y.floor() as i32,
            intensity: (strength.powi(3) * (1.0 - sy)) as f32 * coverage,
        });
    }
    Some(stars)
}

fn starlight(frame: &Frame<'_>, stars: &[Star], row: usize, line: &mut [Rgb]) {
    let scale = frame.full_height / 1440.0;
    let radius = (5.0 * scale) as i32;
    for star in stars {
        let dy = row as i32 - star.y;
        if dy.abs() > radius {
            continue;
        }
        let start = (star.x - radius).max(0) as usize;
        let end = (star.x + radius + 1).max(0) as usize;
        for (col, pixel) in line.iter_mut().enumerate().take(end).skip(start) {
            let dx = col as i32 - star.x;
            *pixel = pixel.mix(hex(0xfff2d9), clamp(glow(dx, dy, scale) * star.intensity));
        }
    }
}

fn meteor(frame: &Frame<'_>, y: f32, line: &mut [Rgb]) {
    let dy = (y - 0.41) * 1440.0;
    let scale = frame.full_height / 1440.0;
    for (col, pixel) in line.iter_mut().enumerate() {
        let dx = (frame.x(col) - 0.596) * 2560.0;
        let along = dx * 0.8660254 - dy * 0.5;
        let across = dx * 0.5 + dy * 0.8660254;
        if across.abs() < 30.0 && along > -1.0 {
            let tail = (-along.max(0.0) / 82.0).exp() * clamp(along + 1.0);
            *pixel = pixel
                .mix(hex(0x49d7e8), 0.22 * tail * bell(across / 5.0))
                .mix(hex(0x9ae8ed), tail * bell(across / 1.15));
        }
        if dx.abs() < 80.0 && dy.abs() < 80.0 {
            let halo = bell(dx / 12.8) * bell(dy / 12.96);
            *pixel = pixel
                .mix(hex(0x49d7e8), 0.37 * halo)
                .mix(hex(0xd8e5ec), clamp(0.5 + (3.3 - dx.hypot(dy)) * scale));
        }
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 409);
    let mut sky = Sky::new(
        &mut study,
        [(0.0, 0x12121d), (0.43, 0x342838), (0.64, 0x733e45), (0.75, 0xee7a4b)],
        0xee683b,
        (0.32, 0.86),
        0.036,
        None,
    )?;
    let stars = stars(frame, &mut study)?;
    let mut ridge =
        |points: &[f64], roughness, colors, cx| Ridge::new(frame, &mut study, points, roughness, colors, cx);
    let mut layers = [
        ridge(
            &[0.67, 0.7, 0.71, 0.75, 0.71, 0.72, 0.69, 0.67, 0.7],
            0.009,
            [0x7d3939, 0xef7652, 0xffc270],
            0.31,
        )?,
        ridge(
            &[0.61, 0.68, 0.74, 0.8, 0.78, 0.75, 0.745, 0.72],
            0.007,
            [0x472836, 0x9f4337, 0xff8451],
            0.3,
        )?,
        ridge(
            &[0.87, 0.86, 0.85, 0.81, 0.79, 0.75, 0.7, 0.59, 0.54],
            0.007,
            [0x241d2a, 0x472533, 0xde6040],
            0.3,
        )?,
        ridge(
            &[0.72, 0.76, 0.84, 0.87, 0.9, 0.91, 0.93, 0.9],
            0.005,
            [0x17151e, 0x1c171f, 0xb45242],
            0.35,
        )?,
    ];
    draw(frame, study, |row, y, line| {
        ridge::paint(frame, row, y, line, &mut layers, |line| {
            sky.paint(frame, row, y, line)?;
            starlight(frame, &stars, row, line);
            Some(())
        })?;
        meteor(frame, y, line);
        Some(())
    })
}
