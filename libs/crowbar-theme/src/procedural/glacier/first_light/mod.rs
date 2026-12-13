// SPDX-License-Identifier: MIT

mod mountains;
mod pack;
mod sky;

use super::super::field::filled;
use super::{
    Field, Frame, HEIGHT, Rgb, Study, clamp, finish, glow, hex, noise, ramp, rgb, terrain::full_columns, x, y,
};
use mountains::Slopes;
use pack::Pack;
use sky::Sky;

fn water(x: f32, y: f32, depth: f32, ripples: f32, shimmer: f32, reflection: Rgb) -> Rgb {
    let blue = ramp(depth / 590.0, &[0xa3d2df, 0x7ac1d3, 0x36869c, 0x124861]);
    let glitter = (ripples - 0.53).max(0.0) * glow(x, y, 1100.0, 970.0, 158.0, 422.0);
    reflection
        .mix(blue, clamp(0.06 + depth / 671.0))
        .mix(hex(0xffe5bb), glow(x, y, 1100.0, 921.0, 294.0, 389.0) * 0.38)
        .mix(hex(0xfffbea), clamp(glitter))
        + rgb(1, 1, 1) * (shimmer * 1.9 + ripples * 2.5)
}

struct Ripples<'a> {
    frame: &'a Frame<'a>,
    waves: Field<'a>,
    ripples: Field<'a>,
}

impl Ripples<'_> {
    fn row(&mut self, row: usize) -> Option<impl Iterator<Item = (usize, f32)> + '_> {
        let scale = self.frame.full_height / HEIGHT;
        let inset = (self.frame.full_height - self.frame.height as f32) * 0.5;
        let depth = (y(self.frame, row) - 854.0).max(0.0);
        let waves = self.waves.row(row)?;
        let ripples = self.ripples.row(row)?;
        Some(waves.iter().zip(ripples).map(move |(a, b)| {
            let ripple = 0.69 * a + b;
            let lookup = (854.0 - depth * (1.04 + 0.12 * ripple) - 3.0 * ripple).clamp(0.0, 853.0);
            let index = ((lookup + 0.5) * scale - 0.5 - inset) as usize;
            (index, ripple)
        }))
    }

    fn first_reflected_row(&mut self, sky_rows: usize) -> Option<usize> {
        let mut first = sky_rows;
        for row in (0..self.frame.height).rev() {
            if first == 0 || y(self.frame, row) <= 853.0 {
                break;
            }
            self.frame.check()?;
            first = first.min(self.row(row)?.map(|(index, _)| index).min()?);
        }
        Some(first)
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let scale = frame.full_height / HEIGHT;
    let pad = ((frame.full_width - frame.width as f32) * 0.5).min((9.0 * scale).round().max(1.0)) as usize;
    let bounds = Frame {
        width: frame.width + pad * 2,
        ..*frame
    };
    let columns = full_columns(frame);
    let mut study = Study::new(frame, 501);
    let mut sky = Sky::new(frame, Slopes::new(&bounds, &columns)?, &mut study)?;
    let mut ripples = Ripples {
        frame,
        waves: noise(&mut study, 27, 548, 2)?,
        ripples: noise(&mut study, 13, 137, 3)?,
    };
    let mut shimmer = noise(&mut study, 56, 380, 3)?;
    let pack = Pack::new(frame, &mut study.rng)?;
    let mut line = filled(frame.width, Rgb::default())?;
    let mut pixels = frame.output()?;
    let mut reflection = Vec::new();
    let sky_rows = (0..frame.height).take_while(|&row| y(frame, row) < 854.0).count();
    let first = ripples.first_reflected_row(sky_rows)?;
    reflection.try_reserve_exact(frame.width * (sky_rows - first)).ok()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = y(frame, row);
        if row < sky_rows {
            sky.draw(frame, row, &mut line)?;
            if row >= first {
                reflection.extend(line.iter().copied().map(Rgb::rgb16));
            }
        }
        if y > 853.0 {
            let depth = (y - 854.0).max(0.0);
            let shimmer = shimmer.row(row)?;
            for (col, (pixel, (index, ripple))) in line.iter_mut().zip(ripples.row(row)?).enumerate() {
                let reflected = Rgb::read16(reflection[(index - first) * frame.width + col]);
                let water = water(x(frame, col), y, depth, ripple, shimmer[col], reflected);
                let color = pack.blend(col, row, water);
                *pixel = if y >= 854.0 { color } else { pixel.mix(color, y - 853.0) };
            }
        }
        for &color in &line {
            pixels.extend_from_slice(&finish(color, &mut study.rng));
        }
    }
    Some(pixels)
}
