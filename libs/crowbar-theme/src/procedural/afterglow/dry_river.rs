// SPDX-License-Identifier: MIT

use super::{
    Field, Frame, Rgb, Study, clamp, draw, filled, hex, ramp, rgb,
    ridge::{self, Ridge},
    sky::Sky,
};

struct Mesa<'a> {
    base: f32,
    height: f32,
    colors: [Rgb; 2],
    sunward: f32,
    contour: Vec<(f32, f32, f32)>,
    blocks: Field<'a>,
    strata: Field<'a>,
}

fn profile(v: f32) -> f32 {
    let stops = [
        (0.0, 1.52),
        (0.22, 0.69),
        (0.32, 0.52),
        (0.35, 0.54),
        (0.4, 0.405),
        (0.78, 0.35),
        (0.9, 0.331),
        (0.93, 0.36),
        (1.0, 0.35),
    ];
    for [(start, a), (end, b)] in stops.array_windows() {
        if v <= *end {
            return a + (b - a) * clamp((v - start) / (end - start));
        }
    }
    0.35
}

impl<'a> Mesa<'a> {
    fn new(
        frame: &Frame<'_>,
        study: &mut Study<'a>,
        [cx, base, width, height]: [f32; 4],
        colors: [u32; 2],
        sunward: f32,
    ) -> Option<Self> {
        let mut blocks = study.field_with_origin([(114, 6, 1.0), (509, 24, 0.42), (1257, 53, 0.19)])?;
        let strata = study.field_with_origin([(4, 98, 1.0), (9, 355, 0.43)])?;
        let first = blocks.row(0)?;
        let mut contour = filled(frame.width, (0.0, 0.0, 0.0))?;
        for (col, edge) in contour.iter_mut().enumerate() {
            if col % 1024 == 0 {
                frame.check()?;
            }
            let u = (frame.x(col) - cx) / width;
            let b = first[1 + col];
            let top = 0.98 + 0.009 * b + 0.028 * (b * 1.5 + 0.4).tanh();
            *edge = (u, top, 0.019 * (u * 3.0).cos());
        }
        Some(Self {
            base,
            height,
            colors: colors.map(hex),
            sunward,
            contour,
            blocks,
            strata,
        })
    }

    fn paint(&mut self, frame: &Frame<'_>, row: usize, y: f32, line: &mut [Rgb]) -> Option<()> {
        let v = (self.base - y) / self.height;
        if !(-1.25..=1.5).contains(&v) {
            return Some(());
        }
        frame.check()?;
        let blocks = self.blocks.row(row + 1)?;
        let strata = self.strata.row(row + 1)?;
        let erosion = blocks[0] * 0.017 + strata[0] * 0.007;
        let blocks = &blocks[1..];
        let strata = &strata[1..];
        let breadth = profile(v);
        let bend = 0.034 * (v * 5.0).sin();
        let [dark, lit] = self.colors;
        for (col, pixel) in line.iter_mut().enumerate() {
            let (u, top, foot_shift) = self.contour[col];
            if u.abs() > 6.0 {
                continue;
            }
            let block = blocks[col];
            let foot = v + 0.006 * block + foot_shift;
            let shadow = 0.34 * (-(foot - 0.015).abs() * 23.0 - (u - 0.45).powi(2)).exp();
            *pixel = pixel.mix(hex(0x612539), shadow);
            let taper = u + 0.032 * v + bend;
            let cliffs = (breadth - taper.abs() + erosion).min(top - v);
            let opacity = clamp(cliffs * self.height * frame.full_height + 0.5) * clamp(foot * 14.0);
            if opacity <= 0.0 {
                continue;
            }
            let left = col.saturating_sub(1);
            let right = (col + 1).min(blocks.len() - 1);
            let slope = (blocks[right] - blocks[left]) / (right - left).max(1) as f32;
            let outcrop = slope * 2.8 * (frame.full_width / 2560.0);
            let light = (taper - outcrop * 0.1) * self.sunward + 0.052 * block + 0.014 * strata[col];
            let texture = rgb(1, 1, 1) * (strata[col] * 3.0 + block * 4.0);
            let face = dark.mix(lit, clamp((light - 0.18) * 4.5)) + texture;
            *pixel = pixel.mix(face.mix(hex(0xff9d60), clamp(0.35 - v * 0.97)), opacity);
        }
        Some(())
    }
}

fn wash(frame: &Frame<'_>, gravel: &mut Field<'_>, row: usize, y: f32, line: &mut [Rgb]) -> Option<()> {
    let depth = y - 0.592;
    if depth <= 0.0 {
        return Some(());
    }
    let center = 0.39 + 0.2 * (13.0 * (1.0 + depth * 8.0).ln()).sin() * depth.sqrt();
    let glow = (-depth * 7.0).exp();
    let gravel = gravel.row(row)?;
    for (col, pixel) in line.iter_mut().enumerate() {
        let bed = (frame.x(col) - center + 0.007 * gravel[col] * depth).abs() - depth * 0.077;
        let light = clamp(0.5 - frame.full_width * bed) * glow;
        *pixel = pixel.mix(hex(0xffbe76), light) + rgb(1, 1, 1) * (gravel[col] * (depth * 92.0).min(3.0));
    }
    Some(())
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 181);
    let mut sky = Sky::new(
        &mut study,
        [(0.0, 0x536278), (0.2, 0xc78d83), (0.4, 0xffa768), (0.53, 0xffd9a0)],
        0xffd999,
        (0.38, 0.48),
        0.16,
        Some((0.48, 0.039)),
    )?;
    let mut horizon = [
        Ridge::new(
            frame,
            &mut study,
            &[0.39, 0.47, 0.51, 0.49, 0.51, 0.52, 0.46, 0.44, 0.47, 0.4],
            0.01,
            [0xc96f54, 0xffbd7a, 0xffdb90],
            0.38,
        )?,
        Ridge::new(
            frame,
            &mut study,
            &[0.37, 0.48, 0.53, 0.54, 0.57, 0.53, 0.485, 0.5, 0.46],
            0.006,
            [0xaa5050, 0xfd9863, 0xffc380],
            0.38,
        )?,
    ];
    let mut mesa = |bounds, colors, sunward| Mesa::new(frame, &mut study, bounds, colors, sunward);
    let mut mesas = [
        mesa([0.49, 0.614, 0.057, 0.101], [0xab5151, 0xfb9658], -1.0)?,
        mesa([0.56, 0.609, 0.028, 0.135], [0xac5350, 0xffaf64], -1.0)?,
        mesa([0.72, 0.656, 0.143, 0.305], [0x783846, 0xe97643], -1.0)?,
        mesa([0.647, 0.67, 0.041, 0.218], [0x793641, 0xf58c4c], -1.0)?,
        mesa([0.202, 0.683, 0.096, 0.278], [0x743044, 0xda5b3a], 1.0)?,
        mesa([0.088, 0.705, 0.141, 0.301], [0x612b3b, 0xbd4d36], 1.0)?,
    ];
    let mut gravel = study.field([(29, 534, 1.0), (125, 1050, 0.3)])?;
    let mut ridge =
        |points: &[f64], roughness, colors, cx| Ridge::new(frame, &mut study, points, roughness, colors, cx);
    let mut foreground = [
        ridge(
            &[0.55, 0.59, 0.66, 0.72, 0.81, 0.91, 0.99, 1.05],
            0.004,
            [0x482235, 0x6e2e38, 0xef7644],
            0.35,
        )?,
        ridge(
            &[1.05, 0.88, 0.85, 0.82, 0.76, 0.695, 0.68, 0.61, 0.59],
            0.004,
            [0x321e2c, 0x4b2530, 0xcb5231],
            0.38,
        )?,
        ridge(
            &[0.74, 0.78, 0.87, 0.9, 0.93, 1.03, 1.0],
            0.003,
            [0x1f1823, 0x291a24, 0xa04533],
            0.37,
        )?,
    ];
    let sand = [(0.58, hex(0xec895d)), (0.7, hex(0xa24d42)), (1.0, hex(0x341e2a))];
    draw(frame, study, |row, y, line| {
        ridge::paint(frame, row, y, line, &mut foreground, |line| {
            let ground = ramp(y, &sand);
            let opacity = clamp((y - 0.58) * frame.full_height);
            if opacity >= 1.0 {
                line.fill(ground);
            } else {
                ridge::paint(frame, row, y, line, &mut horizon, |line| sky.paint(frame, row, y, line))?;
                if opacity > 0.0 {
                    for pixel in &mut *line {
                        *pixel = pixel.mix(ground, opacity);
                    }
                }
            }
            for mesa in &mut mesas {
                mesa.paint(frame, row, y, line)?;
            }
            wash(frame, &mut gravel, row, y, line)
        })
    })
}
