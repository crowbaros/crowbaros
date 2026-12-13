// SPDX-License-Identifier: MIT

use super::{
    Frame, Study,
    color::{Rgb, bell, rgb, smooth},
};

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 9103);
    let mut ripple = study.noise(6, 5, 0.48, 2.0)?;
    let mut silk = study.noise(55, 4, 0.55, 3.0)?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = frame.y(row);
        let ripple = ripple.row(row)?;
        let silk = silk.row(row)?;
        for col in 0..frame.width {
            let x = frame.x(col);
            let u = 1.51 * (x - 0.52) + 0.56 * (y - 0.43);
            let v = 0.99 * (y - 0.394) - 0.67 * (x - 0.48) + 0.086 * (1.42 + 5.2 * y - 2.5 * x).cos();
            let color = glass(u, v, ripple[col], silk[col]);
            pixels.extend_from_slice(&color.pixel(study.rng.normal()));
        }
    }
    Some(pixels)
}

fn glass(u: f32, v: f32, ripple: f32, silk: f32) -> Rgb {
    let mut color = Rgb::default();
    let mut through = 1.0;
    for (index, a) in [0.14, 0.24, 0.46, 0.55, 0.78, 0.91, 1.03].into_iter().enumerate().rev() {
        let i = index as f32;
        let wave = 0.41 * (3.1 * u - 1.72 + a * 3.0).tanh() - 0.137 * (4.1 * u + 2.47 * a).sin();
        let edge = v - 1.44 * a + 0.763 + wave + 0.072 * (5.8 * a + 6.1 * u).cos() + 0.00065 * ripple;
        if edge < -0.2 {
            continue;
        }
        let glow = bell((u - 0.32 * (i * 2.14).sin() + 0.009) / (0.23 + 0.13 * a));
        let opacity = smooth(-0.00089, 0.00089, edge);
        if opacity > 0.0 {
            let width = 0.147 + 0.069 * (3.0 * u + 1.0 + 5.0 * a).sin();
            color += ridge(u, i, edge.max(0.0) / width, glow, ripple, silk) * (through * opacity);
            through *= 1.0 - opacity;
            if through <= 0.0 {
                return color;
            }
        }
        color += rgb(117, 11, 0) * (through * glow * bell(edge / 0.037));
    }
    let sky = 0.22 + 0.91 * bell((u + 0.52) / 0.69) * bell((v + 0.46) / 0.28);
    color + rgb(28, 29, 38) * (through * sky)
}

fn ridge(u: f32, i: f32, depth: f32, glow: f32, ripple: f32, silk: f32) -> Rgb {
    let gloss = (3.2 * u - i * 1.4 + 0.66 * depth).cos();
    let mirror = bell((depth - 0.91 - 0.34 * gloss) / 0.71) * (0.61 - 0.45 * gloss);
    let reflection = bell((depth - 0.46 + 0.26 * gloss) / 0.1);
    let glint = bell((depth - 0.038) / 0.013);
    let sheen = 0.5 + 0.5 * (8.91 * i + u * 6.5 + 0.07 * ripple).sin();
    let threads = (0.5 + 0.5 * (89.0 * depth.powf(0.95) + 4.5 * gloss + 0.24 * ripple).sin()).powi(4);
    let caustic = 0.85 * bell((depth - 0.14 - 0.13 * sheen) / 0.008) + 0.4 * bell((depth - 0.075) / 0.009);
    rgb(51, 51, 60) * (0.09 + 0.52 * mirror + 0.5 * reflection * (1.0 - glow))
        + rgb(136, 142, 167) * ((0.19 + 0.41 * sheen) * (1.0 - glow) * (-depth * 8.0).exp())
        + rgb(216, 27, 3) * (glow * (-depth * 3.5).exp())
        + rgb(140, 112, 34) * (glow * glint)
        + rgb(127, 10, 4) * (glow * bell((depth - 0.43) / 0.092))
        + rgb(36, 28, 30) * ((mirror + 0.4 * glow) * threads * (-depth * 1.45).exp())
        + rgb(127, 77, 36) * (caustic * glow * glow)
        + rgb(17, 9, 7) * (silk * 0.07 + ripple * 0.13)
}
