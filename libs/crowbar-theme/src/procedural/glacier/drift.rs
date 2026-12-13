// SPDX-License-Identifier: MIT

use super::super::{
    color::{bell, unit},
    field::filled,
    patch::Patch,
};
use super::{Frame, HEIGHT, Rgb, Study, facets::Facets, finish, glow, hex, noise, ramp, rgb, x, y};

fn floating_ice(frame: Frame<'_>) -> Option<Facets<'_>> {
    let mut ice = Facets::new(frame)?;
    let (a, b, c, d) = ((1070, 743), (1206, 702), (1361, 637), (1478, 711));
    let (e, f, g) = ((1507, 760), (1321, 814), (1152, 780));
    let (p, q) = ((1239, 761), (1371, 754));
    ice.plane(85, [a, b, c, d, e, f, g])?;
    ice.plane(237, [a, b, c, p])?;
    ice.plane(250, [a, p, g])?;
    ice.plane(184, [p, c, q])?;
    ice.plane(120, [q, c, d])?;
    ice.plane(59, [d, q, e])?;
    ice.plane(95, [e, q, f])?;
    ice.plane(158, [p, q, f])?;
    ice.plane(114, [p, f, g])?;
    ice.plane(214, [b, (1227, 726), c])?;
    ice.plane(200, [a, (1125, 760), g])?;
    ice.plane(171, [(1435, 729), d, e])?;
    ice.plane(193, [q, (1435, 729), e])?;
    ice.plane(206, [p, (1298, 779), f])?;
    ice.plane(142, [g, (1125, 760), p])?;
    ice.plane(123, [a, (1137, 788), (1316, 831), f, g])?;
    ice.plane(63, [f, (1316, 831), (1507, 780), e])?;
    ice.plane(88, [f, (1316, 831), (1437, 798)])?;
    ice.plane(165, [(1094, 782), (1240, 819), (1164, 823)])?;
    ice.plane(241, [(1094, 782), (1190, 802), (1240, 819)])?;
    ice.plane(107, [(960, 761), (1016, 778), (1064, 768)])?;
    ice.plane(216, [(960, 761), (1017, 751), (1064, 768), (1016, 773)])?;
    ice.plane(231, [(1522, 732), (1590, 749), (1552, 751)])?;
    ice.plane(89, [(1522, 732), (1552, 751), (1548, 756)])?;
    ice.plane(89, [(1552, 751), (1590, 749), (1548, 756)])?;
    Some(ice)
}

fn sample(ice: &Facets<'_>, col: usize, row: usize) -> (u8, u8) {
    let mut value = 0_u16;
    let mut alpha = 0_u16;
    for dy in 0..3 {
        let mut sum = 0;
        for dx in 0..3 {
            let face = ice.at(3 * col + dx, 3 * row + dy);
            sum += u16::from(face);
            alpha += 85 * u16::from(face > 0);
        }
        value += (sum + 1) / 3;
    }
    let alpha = (alpha + 1) / 3;
    let value = (value + 1) / 3 * 255 / alpha.max(1);
    (value.min(255) as u8, alpha as u8)
}

struct Floe {
    faces: Patch,
    alpha: Vec<u8>,
    bottom: Vec<usize>,
}

impl Floe {
    fn new(frame: &Frame<'_>) -> Option<Self> {
        let inset_x = 940.0 / 2560.0;
        let inset_y = 585.0 / 1440.0;
        let mut faces = Patch::new(frame, inset_x..1.0 - inset_x, inset_y..1.0 - inset_y)?;
        let bounds = faces.bounds(frame);
        let ice = floating_ice(Frame {
            width: bounds.width * 3,
            height: bounds.height * 3,
            full_width: frame.full_width * 3.0,
            full_height: frame.full_height * 3.0,
            ..bounds
        })?;
        let mut alpha = bounds.plane(0)?;
        let mut bottom = filled(frame.width, frame.height - 1)?;
        let (dx, dy) = faces.local((0.0, 0.0));
        let left = (-dx) as usize;
        let top = (-dy) as usize;
        for row in 0..bounds.height {
            frame.check()?;
            for col in 0..bounds.width {
                let i = row * bounds.width + col;
                (faces.values[i], alpha[i]) = sample(&ice, col, row);
                if alpha[i] > 127 {
                    bottom[left + col] = top + row;
                }
            }
        }
        Some(Self { faces, alpha, bottom })
    }

    fn crystal(&self, frame: &Frame<'_>, col: usize, row: usize) -> Option<(Rgb, f32)> {
        let i = self.faces.index(col, row)?;
        let alpha = self.alpha[i];
        if alpha == 0 {
            return None;
        }
        let x = x(frame, col);
        let y = y(frame, row);
        let mut light = unit(self.faces.values[i]) + 0.069 * ((x + 76.0 + y * 0.37) / 38.0).cos();
        light += glow(x, y, 1400.0, 775.0, 102.0, 19.0) * 0.16;
        let color = ramp(light, &[0x083459, 0x125d93, 0x28abd0, 0x94e6eb, 0xc6edf9, 0xfcffff]);
        Some((color, unit(alpha)))
    }

    fn blend(&self, frame: &Frame<'_>, col: usize, row: usize, waves: f32, mut water: Rgb) -> Rgb {
        let bottom = self.bottom[col];
        if row > bottom {
            let scale = frame.full_height / HEIGHT;
            let depth = (row - bottom) as f32;
            let sample = (row as f32 - 2.1 * depth + 5.0 * waves * scale) as usize;
            if let Some((color, _)) = self.crystal(frame, col, sample.min(frame.height - 1)) {
                water = water.mix(color, 0.52 * (-depth / (27.0 * scale)).exp());
            }
        }
        if let Some((color, alpha)) = self.crystal(frame, col, row) {
            water = water.mix(color, alpha);
        }
        water
    }
}

fn water(x: f32, y: f32, turbulence: f32) -> Rgb {
    let mut water = ramp((y + x * 0.21) / 1978.0, &[0xdeedf6, 0xf7fbff, 0xe0f4f9, 0xb9dbe9]);
    water = water.mix(hex(0xffffff), glow(x, y, 818.0, 476.0, 984.0, 350.0) * 0.76);
    let distance = (x - 1284.0).hypot((y - 758.0 + turbulence) * 3.18);
    let light = 0.65 + 0.35 * (x / 129.0 + y / 170.0).sin();
    for radius in [318.0, 370.0, 426.0, 536.0, 778.0, 1166.0, 1532.0] {
        let d = (distance - radius) / (3.0 + radius / 109.0);
        if d.abs() < 6.0 {
            let wave = bell(d) - bell((d + 1.45) / 0.8);
            water += rgb(1, 1, 1) * (wave * (21.0 - radius / 115.0) * light);
        }
    }
    water
        .mix(hex(0x69b1ce), glow(x, y, 1405.0, 810.0, 261.0, 48.0) * 0.67)
        .mix(hex(0x2681b3), glow(x, y, 1319.0, 776.0, 156.0, 35.0) * 0.67)
        .mix(hex(0xffffff), glow(x, y, 1064.0, 767.0, 181.0, 32.0) * 0.7)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 640);
    let mut ripples = noise(&mut study, 6, 45, 3)?;
    let mut current = noise(&mut study, 6, 6, 3)?;
    let mut waves = noise(&mut study, 70, 440, 2)?;
    let floe = Floe::new(frame)?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = y(frame, row);
        let ripples = ripples.row(row)?;
        let current = current.row(row)?;
        let waves = waves.row(row)?;
        for col in 0..frame.width {
            let water = water(x(frame, col), y, 1.9 * ripples[col] + 5.0 * current[col]);
            let color = floe.blend(frame, col, row, waves[col], water);
            pixels.extend_from_slice(&finish(color, &mut study.rng));
        }
    }
    Some(pixels)
}
