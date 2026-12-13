// SPDX-License-Identifier: MIT

use super::{Frame, Rgb, Study, clamp, field, filled, glow, grain, ink, x, y};
use std::f32::consts::TAU;

fn rings(x: f32, y: f32, pulp: f32, warp: f32) -> Rgb {
    let (dx, dy) = (x - 1490.0, y - 645.0);
    let mut u = 0.85 * dx - 0.53 * dy;
    let mut v = 0.53 * dx + 0.85 * dy;
    v += 81.0 * (u / 260.0).sin() + 36.0 * ((u + v) / 190.0).sin() + 12.0 * pulp;
    u += 92.0 * (v / 235.0).sin() + 18.0 * warp;
    let theta = v.atan2(u * 0.64);
    let radius = v.hypot(u * 0.64) * (1.0 + 0.026 * (5.0 * theta).sin() + 0.057 * (3.0 * theta).cos());
    let ring = radius / 145.0 + 0.12 * (radius / 37.0).sin() + 0.16 * (radius / 93.0).cos();
    let edge = ring.rem_euclid(1.0);
    let light = 0.69 * glow(x, y, 1410.0, 287.0, 816.0, 665.0) + 0.55 * glow(x, y, 330.0, 1305.0, 724.0, 711.0);
    let mut tone = light + 0.15 * (1.3 * ring + theta).sin() + 0.1 * (2.7 * ring).sin() + 0.022 * pulp;
    tone += 0.27 * edge.powi(2) - 0.36 * (-edge * 7.0).exp();
    let color = ink(0x061b19)
        .mix(ink(0x478676), clamp(tone))
        .mix(ink(0xe6edb3), clamp((tone - 0.69) * 1.63));
    let phase = TAU * (ring * 7.0 + 0.29 * (radius / 18.0).sin() + 0.03 * pulp);
    let fine = (0.5 + 0.5 * phase.cos()).powi(24);
    let highlight = light * ((0.34 + 0.13 * (phase / 3.0).sin()) * fine + 1.15 * edge.powi(49));
    color.mix(ink(0xdbdf9f), clamp(highlight))
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 9127);
    let mut pulp = field(&mut study, 7, 5, 6, 0.45)?;
    let mut warp = field(&mut study, 6, 6, 5, 0.4)?;
    let mut pixels = frame.output()?;
    let mut scan = |row, line: &mut [Rgb]| {
        frame.check()?;
        let y = y(frame, row);
        let pulp = pulp.row(row)?;
        let warp = warp.row(row)?;
        for (col, color) in line.iter_mut().enumerate() {
            *color = rings(x(frame, col), y, pulp[col], warp[col]);
        }
        Some(())
    };
    let mut rows = filled(frame.width * 3, Rgb::default())?;
    let (mut above, rest) = rows.split_at_mut(frame.width);
    let (mut line, mut below) = rest.split_at_mut(frame.width);
    scan(0, line)?;
    for row in 0..frame.height {
        frame.check()?;
        if row + 1 < frame.height {
            scan(row + 1, below)?;
        }
        for col in 0..frame.width {
            let top = if row == 0 { line[col] } else { above[col] };
            let bottom = if row + 1 == frame.height { line[col] } else { below[col] };
            let neighbours = top + bottom + line[col.saturating_sub(1)] + line[(col + 1).min(frame.width - 1)];
            let color = line[col] * 0.56 + neighbours * 0.11;
            pixels.extend_from_slice(&grain(color, &mut study.rng));
        }
        (above, line, below) = (line, below, above);
    }
    Some(pixels)
}
