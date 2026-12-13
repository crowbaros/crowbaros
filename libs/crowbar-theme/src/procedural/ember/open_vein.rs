// SPDX-License-Identifier: MIT

use super::{
    Frame, Random, Study, bloom,
    color::{Rgb, bell, clamp, ramp, rgb, smooth, unit},
    relief,
};

struct Plates(Vec<(f32, f32)>);

impl Plates {
    fn new(rng: &mut Random) -> Option<Self> {
        let mut offset = || (0.04 + 0.92 * rng.uniform()) as f32;
        let mut plates = Vec::new();
        plates.try_reserve_exact(64 * 64).ok()?;
        plates.extend((0..64 * 64).map(|_| (offset(), offset())));
        Some(Self(plates))
    }

    fn gap(&self, u: f32, v: f32) -> f32 {
        let col = u.floor() as i32;
        let row = v.floor() as i32;
        let u = u - col as f32;
        let v = v - row as f32;
        let (mut near, mut far) = (10.0_f32, 10.0_f32);
        for j in -1..=1 {
            for i in -1..=1 {
                let index = ((row + j) & 63) * 64 + ((col + i) & 63);
                let (x, y) = self.0[index as usize];
                let d = (u - i as f32 - x).powi(2) + (v - j as f32 - y).powi(2);
                far = far.min(d.max(near));
                near = near.min(d);
            }
        }
        far.sqrt() - near.sqrt()
    }
}

#[derive(Clone, Copy, Default)]
struct Basalt {
    ash: f32,
    exposure: f32,
    side: f32,
    warmth: f32,
    temperature: f32,
    fissures: f32,
    fire: f32,
}

impl Basalt {
    fn lit(self, dx: f32, dy: f32) -> [u8; 4] {
        let normal = (1.0 + dx * dx + dy * dy).sqrt().recip();
        let light = clamp((0.23 + 0.28 * dx + 0.9 * dy) * normal);
        let ash = (self.ash + 0.84 * light * light) * self.exposure;
        let light = clamp((0.4 - self.side * (0.9 * dy + 0.27 * dx)) * normal);
        let rock = rgb(32, 36, 43) * ash + rgb(5, 5, 7) + rgb(119, 25, 4) * (self.warmth * (0.04 + light * light));
        let molten = ramp(
            self.temperature,
            &[
                (0.0, rgb(0, 0, 0)),
                (0.13, rgb(70, 3, 0)),
                (0.28, rgb(180, 12, 1)),
                (0.45, rgb(248, 41, 2)),
                (0.65, rgb(255, 94, 6)),
                (0.84, rgb(255, 169, 28)),
                (1.06, rgb(255, 239, 137)),
            ],
        );
        let transmission = 1.0 - 0.84 * self.fire;
        (rock * transmission + molten).layer(transmission)
    }
}

struct Crust {
    pixels: Vec<u8>,
    heat_map: Vec<u8>,
    fissure_map: Vec<u8>,
}

fn crust(frame: &Frame<'_>, study: &mut Study<'_>) -> Option<Crust> {
    let mut stone = study.noise(5, 6, 0.62, 1.0)?;
    let mut folds = study.noise(26, 6, 0.68, 1.0)?;
    let mut grit = study.noise(135, 4, 0.72, 1.0)?;
    let mut bend = study.noise(8, 7, 0.58, 1.0)?;
    let cracks = Plates::new(&mut study.rng)?;
    let mut lava = study.noise(17, 6, 0.57, 1.7)?;
    let blocks = Plates::new(&mut study.rng)?;
    let mut flint = study.noise(53, 5, 0.69, 1.0)?;
    let mut heat_map = frame.plane(0)?;
    let mut fissure_map = frame.plane(0)?;
    let mut pixels = frame.output()?;
    relief::shade(
        frame,
        |row, line| {
            let y = frame.y(row);
            let stone = stone.row(row)?;
            let folds = folds.row(row)?;
            let grit = grit.row(row)?;
            let bend = bend.row(row)?;
            let lava = lava.row(row)?;
            let flint = flint.row(row)?;
            for (col, sample) in line.iter_mut().enumerate() {
                let x = frame.x(col);
                let stone = stone[col];
                let folds = folds[col];
                let grit = grit[col];
                let bend = bend[col];
                let lava = lava[col];
                let flint = flint[col];
                let u = 0.78 * x + 0.22 * (1.0 - y);
                let v = y - 0.91
                    + 0.77 * x
                    + 0.076 * (10.0 * u - 0.7).sin()
                    + 0.024 * (23.0 * u).sin()
                    + (0.037 * bend + 0.005 * folds);
                let heat = bell((u - 0.61) / 0.23);
                let depth = 0.022 + 0.057 * heat + 0.017 * stone + 0.004 * folds - v.abs();
                let cracks = cracks.gap(
                    14.0 * x + 0.18 * stone + 0.016 * folds,
                    9.0 * y + 0.14 * bend + 0.009 * grit,
                );
                let seams = bell(cracks / 0.035);
                sample.height = 0.023 * stone
                    + 0.007 * folds.abs()
                    + 0.0012 * flint.abs()
                    + 0.00058 * grit
                    + (0.018 * smooth(0.0, 0.16, cracks) - 0.028 * smooth(-0.03, 0.025, depth));
                let edge = depth + 0.013 * seams;
                let (fire, temperature) = if edge > -0.002 {
                    let blocks = blocks.gap(35.0 * x + 0.5 * lava, 26.0 * y + 0.5 * bend + 0.17 * stone);
                    let pockets = smooth(0.25, 0.77, 1.7 * blocks + 0.56 * lava + 0.12 * flint - 2.6 * depth);
                    let surge = 0.05 * (176.0 * v + 2.0 * lava + 0.4 * folds).cos();
                    let liquid = 0.51 + 0.31 * heat + 0.067 * folds + surge - 0.62 * pockets;
                    let edge = edge - 0.019 * pockets;
                    let fire = smooth(-0.002, 0.003, edge);
                    (fire, liquid * (0.54 + 0.46 * smooth(0.0, 0.048, edge)) * fire)
                } else {
                    (0.0, 0.0)
                };
                let fissures = bell(cracks / 0.027) * clamp(0.82 + 0.29 * stone + 0.1 * grit + depth * 4.7);
                sample.material = Basalt {
                    ash: 0.23 + 0.11 * stone + 0.04 * grit + 0.05 * flint,
                    exposure: (0.1 + 0.9 * bell((v + 0.12) / 0.37)) * (1.0 - 0.8 * seams),
                    side: v.signum(),
                    warmth: bell(depth.min(0.0) / 0.038),
                    temperature: temperature.max(0.65 * fissures),
                    fissures,
                    fire,
                };
            }
            Some(())
        },
        |row, col, rock, dx, dy| {
            let i = row * frame.width + col;
            heat_map[i] = (255.0 * rock.temperature) as u8;
            fissure_map[i] = (255.0 * rock.fissures) as u8;
            pixels.extend_from_slice(&rock.lit(dx, dy));
        },
    )?;

    Some(Crust {
        pixels,
        heat_map,
        fissure_map,
    })
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 9101);
    let Crust {
        pixels,
        mut heat_map,
        mut fissure_map,
    } = crust(frame, &mut study)?;
    let mut glow = frame.copy_mask(&heat_map)?;
    bloom(frame, &mut heat_map, 0.052)?;
    bloom(frame, &mut fissure_map, 0.004)?;
    bloom(frame, &mut glow, 0.008)?;
    study.finish(pixels, |row, col, pixel| {
        let i = row * frame.width + col;
        let rock = rgb(139, 20, 2) * unit(heat_map[i]) + rgb(45, 5, 1) * unit(fissure_map[i]);
        Rgb::read(pixel) + rock * unit(pixel[3]) + rgb(82, 27, 3) * unit(glow[i])
    })
}
