// SPDX-License-Identifier: MIT

mod iceberg;
mod sky;

use super::super::field::filled;
use super::{
    Field, Frame, HEIGHT, Rgb, Study, clamp, finish, glow, hex, layers, noise, ramp, rgb, soften,
    terrain::full_columns, x, y,
};
use iceberg::Iceberg;
use sky::{Sky, Specks};

#[derive(Clone, Copy, Default)]
struct Water {
    distance: f32,
    ripples: f32,
    rays: f32,
}

impl Water {
    fn shade(self, x: f32, y: f32, sky: Rgb, ice: Option<Rgb>) -> Rgb {
        let depth = self.distance.max(0.0);
        let submersion = clamp((self.distance + self.ripples) / 2.0);
        if submersion <= 0.0 {
            return ice.unwrap_or(sky);
        }
        let water = ramp(depth / 740.0, &[0x0e6180, 0x093b62, 0x062141, 0x041126, 0x040c19]);
        let light = glow(x, y, 876.0, 616.0, 500.0, 315.0) * (0.32 + 0.08 * self.rays);
        let water = water.mix(hex(0x41d6f3), clamp(light));
        if let Some(ice) = ice {
            let submerged = ice.mix(water, clamp(0.25 + depth / 690.0)).tint(0.21, 0.87, 0.99);
            ice.mix(submerged, submersion)
        } else {
            sky.mix(water, submersion)
        }
    }

    fn scatter(self, color: Rgb, dust: f32) -> Rgb {
        let foam = (-(self.distance + 4.0 * self.ripples).abs() / 10.0).exp();
        let mut sea = color.mix(hex(0xa6f7ff), clamp(foam * (0.45 + 0.34 * self.ripples)));
        sea += rgb(1, 1, 1) * ((-self.distance.abs() / 45.0).exp() * self.ripples * 11.0);
        if self.distance > 0.0 {
            sea += hex(0x071017) * (self.rays.max(0.0) * (-self.distance / 174.0).exp());
            sea += rgb(1, 1, 1) * (dust * (-self.distance / 376.0).exp());
        }
        sea
    }
}

struct Sea<'a> {
    surface: Field<'a>,
    ripples: Field<'a>,
    rays: Vec<f32>,
    line: Vec<Water>,
}

impl<'a> Sea<'a> {
    fn new(frame: &Frame<'_>, study: &mut Study<'a>) -> Option<Self> {
        let surface = noise(study, 10, 3, 4)?;
        let ripples = noise(study, 38, 480, 2)?;
        let strip = Frame {
            width: frame.full_width.round() as usize,
            height: 8,
            full_height: 8.0,
            ..*frame
        };
        let mut rays = filled(strip.width, 0.0)?;
        rays.copy_from_slice(study.field_at(&strip, layers(42, 2, 3))?.row(0)?);
        Some(Self {
            surface,
            ripples,
            rays,
            line: filled(frame.width, Water::default())?,
        })
    }

    fn row(&mut self, frame: &Frame<'_>, row: usize) -> Option<&[Water]> {
        let y = y(frame, row);
        let scale = frame.full_height / HEIGHT;
        let surface = self.surface.row(row)?;
        let ripples = self.ripples.row(row)?;
        for (col, water) in self.line.iter_mut().enumerate() {
            let distance = y - (645.0 + surface[col] * 6.0);
            let ray_x = (x(frame, col) - 885.0) / (1.0 + distance.max(0.0) / 850.0) + 1100.0;
            let index = ((ray_x + 0.5) * scale - 0.5) as usize;
            *water = Water {
                distance,
                ripples: ripples[col],
                rays: self.rays[index.min(self.rays.len() - 1)],
            };
        }
        Some(&self.line)
    }
}

fn scene<'a>(
    frame: &Frame<'_>,
    bounds: &'a Frame<'a>,
    pad: usize,
    study: &mut Study<'a>,
    sea: &mut Sea<'a>,
    mut sky: Sky,
) -> Option<Vec<[u8; 4]>> {
    let columns = full_columns(bounds);
    let mut berg = Iceberg::new(bounds, &columns, study)?;
    let mut background = filled(frame.width, Rgb::default())?;
    let mut ice = filled(frame.width, None)?;
    let mut pixels = frame.plane([0; 4])?;
    for row in 0..pad + frame.height {
        frame.check()?;
        let water = sea.row(bounds, row)?;
        let visible = berg.displace(row, water)?;
        if row < pad {
            continue;
        }
        let y = y(bounds, row);
        if y < 720.0 {
            sky.draw(frame, row - pad, y, &mut background);
        }
        ice.fill(None);
        if visible {
            berg.shade(row, &mut ice)?;
        }
        let start = (row - pad) * frame.width;
        for col in 0..frame.width {
            let color = water[col].shade(x(frame, col), y, background[col], ice[col]);
            pixels[start + col] = color.pixel(0.0);
        }
    }
    Some(pixels)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let scale = frame.full_height / HEIGHT;
    let lookback = if y(frame, 0) > 690.0 { 2.0 } else { 144.0 };
    let pad = ((frame.full_height - frame.height as f32) * 0.5).min((lookback * scale).ceil()) as usize;
    let bounds = Frame {
        height: frame.height + pad * 2,
        ..*frame
    };
    let mut study = Study::new(&bounds, 173);
    let sky = Sky::new(frame, &mut study)?;
    let mut sea = Sea::new(frame, &mut study)?;
    let mut pixels = scene(frame, &bounds, pad, &mut study, &mut sea, sky)?;
    soften(frame, &mut pixels, 0.60)?;
    let mut dust = Specks::new(frame, &mut study.rng, 0.9985, 59000.0)?;
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let water = sea.row(&bounds, row + pad)?;
        let dust = dust.row(row);
        for (col, pixel) in line.iter_mut().enumerate() {
            let color = water[col].scatter(Rgb::read(pixel), dust[col]);
            *pixel = finish(color, &mut study.rng);
        }
    }
    Some(pixels.into_flattened())
}
