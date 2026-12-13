// SPDX-License-Identifier: MIT

mod lake;

use super::{
    Field, Frame, Rgb, Study, WIDTH, bell,
    branches::Branches,
    clamp, field, filled,
    forest::{Tree, forest, profile, ridge},
    glow, grain, ink,
    mask::{Coverage, Mask},
    x, y,
};
use crate::procedural::color::unit;

const LAKE: f32 = 842.0;

const PEAKS: &[(u16, u16)] = &[
    (0, 492),
    (220, 361),
    (415, 409),
    (704, 269),
    (819, 345),
    (866, 321),
    (1062, 434),
    (1197, 388),
    (1510, 556),
    (1900, 520),
    (2100, 479),
    (2500, 536),
    (2560, 485),
];

struct Mountain<'a> {
    clouds: Field<'a>,
    edge: Vec<f32>,
    texture: Field<'a>,
    folds: Field<'a>,
    width: usize,
}

impl Mountain<'_> {
    fn paint(&mut self, frame: &Frame<'_>, row: usize, line: &mut [Rgb]) -> Option<()> {
        let y = y(frame, row);
        let clouds = self.clouds.row(row)?;
        let texture = self.texture.row(row)?;
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = x(frame, col);
            let cloud = clouds[col];
            let sky = ink(0xa6c6c1)
                .mix(ink(0xfaf8e9), clamp(y / 635.0 + cloud * 0.042))
                .mix(ink(0xffefcf), glow(x, y, 1620.0, 416.0, 970.0, 365.0) * 0.93);
            let mask = clamp((y - self.edge[col]) * 0.54);
            let haze = clamp(0.25 + (y - 263.0) / 435.0 + cloud * 0.1);
            if mask <= 0.0 || haze >= 1.0 {
                *pixel = sky;
                continue;
            }
            let texture = texture[col];
            let cut = 707.0 + (x - 707.0) * 430.0 / (y + 140.0) + 12.0 * texture;
            let sample = ((cut + 0.5) * (self.width as f32 / WIDTH) - 0.5) as i32;
            let folds = self.folds.sample(sample.rem_euclid(self.width as i32) as usize, row);
            let sun = ((x - 740.0 + 18.0 * texture - 23.0 * folds) / 65.0).tanh();
            let light = 0.42 + 0.26 * sun + 0.19 * folds + 0.06 * texture;
            let snow = (316.0 - y + 47.0 * folds + 25.0 * texture + 36.0 * sun) / 23.0;
            let rock = ink(0x567582)
                .mix(ink(0xf1eacb), clamp(light))
                .mix(ink(0xfff8e2), clamp(snow));
            *pixel = sky.mix(rock, mask).mix(sky, haze);
        }
        Some(())
    }
}

struct Range<'a> {
    trees: Coverage,
    fog: Field<'a>,
    color: Rgb,
    level: f32,
}

fn ranges<'a>(frame: &Frame<'_>, study: &mut Study<'a>, rand: &mut Branches) -> Option<[Range<'a>; 3]> {
    let mut range = |points: &[(u16, u16)], height, color, level| {
        let ground = ridge(study, points, 13.0)?;
        Some(Range {
            trees: forest(frame, rand, &ground, height, &[])?,
            fog: field(study, 6, 36, 5, 0.54)?,
            color: ink(color),
            level,
        })
    };
    Some([
        range(
            &[
                (0, 394),
                (455, 558),
                (720, 574),
                (1235, 749),
                (1537, 724),
                (2130, 621),
                (2560, 520),
            ],
            22.0,
            0x709388,
            699.0,
        )?,
        range(
            &[(0, 541), (480, 695), (930, 881), (1590, 792), (2200, 670), (2560, 621)],
            43.0,
            0x426458,
            765.0,
        )?,
        range(
            &[(0, 678), (540, 809), (780, 901), (1500, 1050), (2240, 807), (2560, 730)],
            68.0,
            0x22473e,
            824.0,
        )?,
    ])
}

fn island(frame: &Frame<'_>, study: &mut Study<'_>, rand: &mut Branches) -> Option<(Coverage, Vec<f32>)> {
    let mut shore = study.profile_at(171, 4, 0.54, WIDTH as usize, WIDTH)?;
    for (i, z) in shore.iter_mut().enumerate() {
        *z = LAKE + 12.0 + (-53.0 + 7.0 * *z) * bell((i as f32 - 1420.0) / 195.0);
    }
    let mut trees: [Tree; 128] = [(0.0, 0.0, 0.0); 128];
    trees[..8].copy_from_slice(&[
        (1274.0, 833.0, 143.0),
        (1348.0, 826.0, 252.0),
        (1410.0, 819.0, 186.0),
        (1447.0, 814.0, 358.0),
        (1478.0, 817.0, 243.0),
        (1546.0, 829.0, 189.0),
        (1586.0, 835.0, 90.0),
        (1618.0, 840.0, 68.0),
    ]);
    for tree in &mut trees[8..] {
        let x = rand.uniform(1234.0, 1609.0);
        let height = rand.uniform(25.0, 145.0) * (-((x - 1430.0) / 164.0).powi(2)).exp();
        *tree = (x, f64::from(LAKE), height);
    }
    Some((forest(frame, rand, &shore, 0.0, &trees)?, profile(frame, &shore)?))
}

fn flock(frame: &Frame<'_>) -> Option<Coverage> {
    let mut mask = Mask::new(frame)?;
    for (x, y, span, tilt) in [
        (934.0, 554.0, 22.0, 0.5),
        (1016.0, 526.0, 27.0, -0.11),
        (1092.0, 565.0, 19.0, -0.32),
        (1119.0, 551.0, 12.0, 0.0),
    ] {
        for side in [-1.0, 1.0] {
            let dx = side * span * 0.5;
            let dy = (tilt * side - 0.35) * span * 0.5;
            mask.polygon(
                [
                    (x, y),
                    (x + dx * 0.51, y + dy * 0.48 - 1.5),
                    (x + dx, y + dy),
                    (x, y + 2.0),
                ],
                255,
            )?;
        }
    }
    mask.coverage(frame)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 3719);
    let mut rand = Branches::new(3719);
    let clouds = field(&mut study, 4, 17, 6, 0.54)?;
    let edge = profile(frame, &ridge(&mut study, PEAKS, 17.0)?)?;
    let texture = field(&mut study, 15, 19, 7, 0.62)?;
    let panorama = Frame {
        width: frame.full_width.round() as usize,
        ..*frame
    };
    let mut study = study.on_frame(&panorama);
    let folds = field(&mut study, 80, 6, 5, 0.63)?;
    let mut mountain = Mountain {
        clouds,
        edge,
        texture,
        folds,
        width: panorama.width,
    };
    let mut study = study.on_frame(frame);
    let mut ranges = ranges(frame, &mut study, &mut rand)?;
    let (island, shore) = island(frame, &mut study, &mut rand)?;
    let mut stones = field(&mut study, 318, 355, 3, 0.54)?;
    let mut lake = lake::Lake::new(frame, &mut study)?;
    let flock = flock(frame)?;
    let mut pixels = frame.output()?;
    let mut line = filled(frame.width, Rgb::default())?;
    for row in 0..lake.horizon {
        frame.check()?;
        let y = y(frame, row);
        mountain.paint(frame, row, &mut line)?;
        for range in &mut ranges {
            frame.check()?;
            let trees = range.trees.row(row);
            let fog = range.fog.row(row)?;
            for (col, pixel) in line.iter_mut().enumerate() {
                let haze = (y - range.level + 147.0 + 19.0 * fog[col]) / 166.0;
                *pixel = pixel.mix(range.color, unit(trees[col])).mix(ink(0xecf2e0), clamp(haze));
            }
        }
        let island = island.row(row);
        let stones = stones.row(row)?;
        let flock = flock.row(row);
        for (col, &pixel) in line.iter().enumerate() {
            let land = unit(island[col]);
            let moss = (0.18 + 0.18 * stones[col]).clamp(0.0, 0.55);
            let color = pixel
                .mix(ink(0x1a3b33), land)
                .mix(ink(0xbdc692), clamp((y - shore[col] + 2.0) / 36.0 * land * moss));
            lake.reflect(row, color);
            let bird = color.mix(ink(0x29453b), unit(flock[col]) * 0.74);
            pixels.extend_from_slice(&grain(bird, &mut study.rng));
        }
    }
    drop((mountain, ranges, island, stones, flock));
    lake.paint(frame, &mut study.rng, &mut pixels)?;
    Some(pixels)
}
