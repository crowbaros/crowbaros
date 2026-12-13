// SPDX-License-Identifier: MIT

mod columns;

use super::super::{ASPECT, field::Field};
use super::{
    Frame, Patch, Random, Study, bloom,
    color::{Rgb, bell, clamp, rgb, smooth, unit},
    relief, shape,
};
use columns::Columns;

const CX: f32 = 0.395;
const CY: f32 = 0.502;

struct Rock<'a> {
    mineral: Field<'a>,
    basalt: Field<'a>,
    grit: Field<'a>,
}

impl Rock<'_> {
    fn displace(&mut self, frame: &Frame<'_>, columns: &mut Columns) -> Option<()> {
        let mut ids = frame.plane(0)?;
        for row in 0..frame.height {
            frame.check()?;
            let mineral = self.mineral.row(row)?;
            let basalt = self.basalt.row(row)?;
            let grit = self.grit.row(row)?;
            for col in 0..frame.width {
                let dx = frame.full_height * (0.00087 * mineral[col] + 0.00032 * grit[col]);
                let dy = frame.full_height * (0.00042 * basalt[col] + 0.00031 * grit[col]);
                let x = col
                    .saturating_add_signed(dx.round_ties_even() as isize)
                    .min(frame.width - 1);
                let y = row
                    .saturating_add_signed(dy.round_ties_even() as isize)
                    .min(frame.height - 1);
                ids[row * frame.width + col] = columns.ids[y * frame.width + x];
            }
        }
        columns.ids = ids;
        Some(())
    }
}

fn edges(frame: &Frame<'_>, columns: &Columns) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut caps = frame.plane(0)?;
    let mut rim = frame.plane(0)?;
    let ids = &columns.ids;
    for row in 0..frame.height {
        frame.check()?;
        for col in 0..frame.width {
            let i = row * frame.width + col;
            if columns.face(i).cap() {
                caps[i] = 255;
            }
            if row > 0 && col > 0 && (ids[i] != ids[i - frame.width] || ids[i] != ids[i - 1]) {
                rim[i] = 255;
            }
        }
    }
    bloom(frame, &mut caps, 0.014)?;
    bloom(frame, &mut rim, 0.0014)?;
    Some((caps, rim))
}

fn flame(u: f32, y: f32, mineral: f32, basalt: f32) -> (u8, u8) {
    let height = (CY - y) / 0.111;
    let t = clamp(height);
    let center = u + 0.016 * t * t + 0.0055 * (10.0 * t).sin() + 0.0028 * mineral;
    let width = 0.016 * (1.0 - t).powf(0.84) * (1.07 + 0.07 * basalt + 0.14 * mineral);
    let mask = smooth(-0.0005, 0.004, width - center.abs()) * smooth(-0.024, 0.065, height);
    let crack = bell((y - CY + 0.0016 * basalt + 0.0012 * mineral) / 0.002) * bell(u / 0.046);
    let fringe = bell((center.abs() - 0.019 + 0.007 * (17.0 * t).sin() + 0.002 * basalt) / 0.0036)
        * smooth(0.011, 0.11, height)
        * smooth(0.73, 0.26, height)
        * clamp(0.78 + 0.18 * mineral);
    let mask = crack.max(mask * smooth(1.0, 0.95, t)).max(fringe);
    let frost = bell(center / 0.007) * smooth(0.69, 0.03, t);
    ((mask * 255.0) as u8, (frost * 255.0 + 0.5) as u8)
}

#[derive(Clone, Copy, Default)]
struct Material {
    light: f32,
    texture: f32,
    bevel: f32,
    side: f32,
    heat: f32,
    fire: f32,
}

impl Material {
    fn lit(self, nx: f32, ny: f32) -> (Rgb, f32) {
        let highlight = clamp((0.34 + 0.76 * nx + 0.61 * ny) / (1.0 + nx * nx + ny * ny).sqrt());
        let surface = (0.75 + 0.68 * highlight.powi(5) + self.texture) * self.light;
        let rim = self.bevel * (0.65 + 1.93 * highlight.powi(3) + self.texture) * self.light;
        let color = rgb(45, 46, 53) * surface
            + rgb(4, 4, 6)
            + rgb(77, 79, 91) * rim
            + rgb(16, 17, 22) * self.side
            + rgb(246, 43, 3) * self.fire
            + rgb(90, 60, 5) * (self.fire * self.fire)
            + rgb(194, 22, 2) * (self.heat * self.bevel * (0.58 + highlight));
        (color, surface + self.bevel)
    }
}

struct Scene {
    pixels: Vec<u8>,
    fire: Vec<u8>,
    blue: Patch,
    mask: Patch,
    frost: Vec<u8>,
}

fn scene(frame: &Frame<'_>, study: &mut Study<'_>) -> Option<Scene> {
    let mut columns = Columns::new(frame, &mut study.rng)?;
    let mut rock = Rock {
        mineral: study.noise(14, 6, 0.67, 1.0)?,
        basalt: study.noise(62, 5, 0.62, 0.39)?,
        grit: study.noise(153, 4, 0.65, 1.0)?,
    };
    rock.displace(frame, &mut columns)?;
    let (mut caps, rim) = edges(frame, &columns)?;
    let mut joints = study.noise(5, 5, 0.51, 0.47)?;
    let mut pixels = frame.output()?;
    let mut blue = Patch::new(frame, 0.18..0.61, 0.28..0.73)?;
    let mut mask = Patch::new(frame, 0.27..0.52, 0.31..0.60)?;
    let mut frost = mask.bounds(frame).plane(0)?;

    relief::shade(
        frame,
        |row, line| {
            let y = frame.y(row);
            let mineral = rock.mineral.row(row)?;
            let basalt = rock.basalt.row(row)?;
            let grit = rock.grit.row(row)?;
            let joints = joints.row(row)?;
            for (col, sample) in line.iter_mut().enumerate() {
                let i = row * frame.width + col;
                let x = frame.x(col);
                let face = columns.face(i);
                let depth = face.depth(x, y);
                let shade = columns.shade(frame, col, row);
                let mineral = mineral[col];
                let basalt = basalt[col];
                let grit = grit[col];
                let bevel = unit(rim[i]);
                let breaks = bell((joints[col] + 0.09 * mineral) / 0.041) * smooth(-0.23, 1.31, mineral + 0.18 * grit);
                let texture = 0.085 * mineral + 0.049 * grit + 0.035 * basalt - 0.29 * breaks;
                let fissure = y - 0.59 + (x - 0.45) * 0.32 + 0.085 * (10.0 * x).sin();
                let heat = bell(fissure / 0.078) * (0.83 + 0.24 * (14.0 * x).sin());
                let (light, side, fire) = if face.cap() {
                    (face.tone, 0.0, 0.0)
                } else {
                    let light = face.tone * face.side * (-depth * 4.2).exp();
                    let side = (0.17 + 0.14 * basalt + 0.12 * mineral) * shade;
                    let embers = heat * smooth(0.008, 0.12, depth) * (1.0 - 0.27 * face.side + 0.53 * texture);
                    (light, side, embers * (0.51 + 2.47 * unit(caps[i])))
                };
                sample.height = 0.0018 * mineral.abs() + 0.00045 * grit - 0.018 * bevel - 0.003 * breaks;
                sample.material = Material {
                    light: light * shade,
                    texture,
                    bevel,
                    side,
                    heat,
                    fire,
                };
                caps[i] = (fire * 255.0) as u8;
                if let Some(k) = mask.index(col, row) {
                    (mask.values[k], frost[k]) = flame((x - CX) * ASPECT, y, mineral, basalt);
                }
            }
            Some(())
        },
        |row, col, material, nx, ny| {
            let (color, reflectance) = material.lit(nx, ny);
            if let Some(k) = blue.index(col, row) {
                let radius = ((frame.x(col) - CX) * ASPECT).hypot((frame.y(row) - CY) * 1.76);
                blue.values[k] = (bell(radius / 0.12) * reflectance * 64.0 + 0.5) as u8;
            }
            pixels.extend_from_slice(&color.radiance());
        },
    )?;
    Some(Scene {
        pixels,
        fire: caps,
        blue,
        mask,
        frost,
    })
}

fn lens(frame: &Frame<'_>, pixels: &mut [u8], fire: &mut [u8], blue: &Patch) -> Option<()> {
    bloom(frame, fire, 0.038)?;
    let mut channel = frame.plane(0)?;
    for (c, (glow, ice)) in [(179.0, 22.0), (22.0, 89.0), (2.0, 108.0)].into_iter().enumerate() {
        let radiance = |p: &[u8; 4], i: usize| f32::from(p[c]) * f32::from(p[3]) + glow * unit(fire[i]);
        for (row, line) in pixels.chunks_exact(4 * frame.width).enumerate() {
            frame.check()?;
            for (col, pixel) in line.as_chunks::<4>().0.iter().enumerate() {
                let i = row * frame.width + col;
                channel[i] = radiance(pixel, i) as u8;
            }
        }
        bloom(frame, &mut channel, 0.004)?;
        for (row, line) in pixels.chunks_exact_mut(4 * frame.width).enumerate() {
            frame.check()?;
            let y = frame.y(row);
            let distance = smooth(0.12, 0.47, (y - 0.513).abs());
            let vignette = 0.34 + 0.66 * bell((y - 0.54) / 0.36);
            for (col, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let i = row * frame.width + col;
                let value = radiance(pixel, i);
                let focus = value + (f32::from(channel[i]) - value) * distance;
                pixel[c] = (focus * vignette
                    + ice * blue.index(col, row).map_or(0.0, |k| f32::from(blue.values[k]) / 64.0)
                    + 0.5) as u8;
            }
        }
    }
    Some(())
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 9105);
    let Scene {
        mut pixels,
        mut fire,
        blue,
        mask,
        frost,
    } = scene(frame, &mut study)?;
    lens(frame, &mut pixels, &mut fire, &blue)?;
    let glow = mask.glow(frame, 0.016)?;
    for (row, line) in pixels.chunks_exact_mut(4 * frame.width).enumerate() {
        frame.check()?;
        for (col, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut color = Rgb::read(pixel);
            if let Some(k) = mask.index(col, row) {
                let ice = rgb(73, 215, 232).mix(rgb(216, 229, 236), unit(frost[k]));
                color += rgb(9, 127, 149) * unit(glow[k]);
                color = color.mix(ice, unit(mask.values[k]));
            }
            *pixel = color.pixel(study.rng.normal());
        }
    }
    Some(pixels)
}
