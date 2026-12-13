// SPDX-License-Identifier: MIT

use super::{Frame, Rgb, Study, clamp, finish, glow, hex, noise, ramp, x, y};

fn fold(x: f32, y: f32, turbulence: f32, specks: f32) -> Rgb {
    let u = (x - 1470.0) / 1060.0;
    let v = (y - 596.0) / 970.0;
    let radius = u.hypot(v * 0.86);
    let twist = 2.75 * (-radius * radius * 1.3).exp() - 1.55;
    let (sin, cos) = twist.sin_cos();
    let a = u * cos + v * sin;
    let b = v * cos - u * sin;
    let bow = 0.17 * (5.3 * a - 1.2 * b).sin() * (2.3 * b).cos();
    let t = b + 0.41 * a + bow + 0.0042 * turbulence;
    let veins = t + 0.017 * (5.0 * b + 8.1 * a).cos();
    let mut light = 0.365 - 0.137 * v + 0.23 * (4.2 * a + 2.1 * b).sin();
    light += 0.24 * (6.2 * t + 1.3 * a).cos() + 0.09 * (8.2 * t - 1.6 * b).cos();
    light += 0.11 * (22.0 * t).sin() + 0.035 * (61.0 * t + 3.0 * a).cos();
    light += 0.008 * (319.0 * veins).sin() + 0.013 * (175.0 * t).sin() * (11.0 * a).sin();
    light += 0.18 * glow(x, y, 1120.0, 308.0, 694.0, 444.0);
    let mut ice = ramp(
        light,
        &[0x06152e, 0x122c67, 0x184b8c, 0x137faf, 0x38c7d5, 0xadeff2, 0xf7ffff],
    );
    let shine = 0.75 + 0.34 * (a * 5.0).sin();
    for (center, width) in [(-0.46, 0.13), (-0.13, 0.09), (0.12, 0.23), (0.74, 0.12)] {
        let d = veins - center;
        let foam = (-d.abs() / if d > 0.0 { width } else { 0.001 }).exp();
        let rim = (-d.abs() * 270.0).exp();
        let grain = (-(d - 0.024).abs() * 24.0).exp() * specks;
        ice = ice.mix(hex(0xdeffff), clamp((0.46 * foam + 0.51 * rim + 0.74 * grain) * shine));
    }
    ice
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 817);
    let mut turbulence = noise(&mut study, 6, 4, 4)?;
    let mut specks = noise(&mut study, 1247, 699, 2)?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = y(frame, row);
        let turbulence = turbulence.row(row)?;
        let specks = specks.row(row)?;
        for col in 0..frame.width {
            let ice = fold(x(frame, col), y, turbulence[col], (specks[col] - 1.45).max(0.0));
            pixels.extend_from_slice(&finish(ice, &mut study.rng));
        }
    }
    Some(pixels)
}
