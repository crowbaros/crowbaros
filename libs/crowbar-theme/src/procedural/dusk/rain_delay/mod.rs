// SPDX-License-Identifier: MIT

mod glass;
mod street;

use super::{Frame, HEIGHT, Random, Study, WIDTH, bell, bloom, clamp, filled, finish, resample};
use glass::Glass;
use street::Street;

type Color = [f32; 3];

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 91103);
    let mut street = Street::new(frame, &mut study.rng)?;
    let mut wet = refraction(frame, &mut street, &mut study.rng)?;
    focus(frame, &street, &mut wet)?;
    let mut pixels = frame.output()?;
    for line in wet.chunks_exact(frame.width) {
        frame.check()?;
        for &[r, g, b] in line {
            pixels.extend_from_slice(&[r as u8, g as u8, b as u8, 255]);
        }
    }
    finish(frame, study, pixels)
}

fn refraction(frame: &Frame<'_>, street: &mut Street, rng: &mut Random) -> Option<Vec<[u16; 3]>> {
    let glass = Glass::new(frame, rng)?;
    let scale = frame.full_height / HEIGHT;
    let mut wet = Vec::new();
    wet.try_reserve_exact(frame.width * frame.height).ok()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = frame.y(row) * HEIGHT - 0.5;
        let light = 0.83 + 0.17 * bell((y - 683.0) / 448.0);
        let v = street.top + row;
        for col in 0..frame.width {
            if col % 1024 == 0 {
                frame.check()?;
            }
            let u = street.left + col;
            let mut base = street.sample(frame, u, v)?;
            if let Some((depth, dx, dy)) = glass.at(frame, col, row) {
                let x = (u as f32 + dx * 489.0 * scale) as usize;
                let y = (v as f32 + dy * 414.0 * scale) as usize;
                let ray = street.sample(frame, x, y)?;
                let shade = 1.0 - ((dx * dx + dy * dy).powf(0.95) * 0.81).min(0.72);
                let caustic = (-16.0 * ((dy + 0.64).powi(2) + (dx - 0.27).powi(2))).exp();
                let reflection = (-64.0 * ((dy - 0.33).powi(2) + (dx + 0.43).powi(2))).exp();
                for c in 0..3 {
                    let lens = (ray[c] * 1.15 + base[c] * 0.21) * shade
                        + [222.0, 217.0, 255.0][c] * caustic * 0.75
                        + [252.0, 223.0, 255.0][c] * reflection * 0.41;
                    base[c] = base[c] * (1.0 - depth) + lens * depth;
                }
            }
            wet.push(base.map(|v| (v * light * 128.0) as u16));
        }
    }
    Some(wet)
}

fn focus(frame: &Frame<'_>, street: &Street, wet: &mut [[u16; 3]]) -> Option<()> {
    let mut mist = frame.plane(0_u8)?;
    for c in 0..3 {
        for (src, dst) in wet.chunks_exact(frame.width).zip(mist.chunks_exact_mut(frame.width)) {
            frame.check()?;
            for (pixel, value) in src.iter().zip(dst) {
                *value = ((u32::from(pixel[c]) + 64) / 128).min(255) as u8;
            }
        }
        bloom(frame, &mut mist, 3.0 / HEIGHT)?;
        for (row, (src, dst)) in mist
            .chunks_exact(frame.width)
            .zip(wet.chunks_exact_mut(frame.width))
            .enumerate()
        {
            frame.check()?;
            for (col, (&value, pixel)) in src.iter().zip(dst).enumerate() {
                let hazy = f32::from(value);
                let sharp = (f32::from(pixel[c]) + 0.5) / 128.0;
                let adjusted = hazy + (sharp - hazy) * street.focus(col, row);
                pixel[c] = u16::from((adjusted + 0.5) as u8);
            }
        }
    }
    Some(())
}
