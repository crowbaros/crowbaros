// SPDX-License-Identifier: MIT

use super::mask::Coverage;
use super::{
    Field, Frame, HEIGHT, Rgb, Study, bell,
    branches::Branches,
    clamp, field, filled,
    forest::{Tree, forest, ridge},
    glow, grain, ink, rgb, x, y,
};
use crate::procedural::color::unit;

const GIANTS: [Tree; 9] = [
    (97.0, 1150.0, 770.0),
    (381.0, 1270.0, 695.0),
    (566.0, 1330.0, 1072.0),
    (747.0, 1360.0, 630.0),
    (948.0, 1460.0, 610.0),
    (1864.0, 1450.0, 465.0),
    (2143.0, 1420.0, 889.0),
    (2288.0, 1360.0, 563.0),
    (2570.0, 1260.0, 924.0),
];

struct Range<'a> {
    trees: Coverage,
    bank: Field<'a>,
    level: Vec<f32>,
    color: Rgb,
    amount: f32,
}

fn ranges<'a>(frame: &Frame<'_>, study: &mut Study<'a>, rand: &mut Branches) -> Option<[Range<'a>; 5]> {
    let mut range = |points: &[(u16, u16)], roughness, height, color, level, amount| {
        let ground = ridge(study, points, roughness)?;
        let trees = forest(frame, rand, &ground, height, &[])?;
        let bank = field(study, 6, 13, 7, 0.59)?;
        let mut fog = study.profile(4, 4, 0.38)?;
        for z in &mut fog {
            *z = level + 74.0 * *z;
        }
        Some(Range {
            trees,
            bank,
            level: fog,
            color: ink(color),
            amount,
        })
    };
    Some([
        range(
            &[
                (0, 303),
                (400, 365),
                (900, 488),
                (1120, 468),
                (1430, 556),
                (1980, 338),
                (2240, 374),
                (2560, 189),
            ],
            32.0,
            12.0,
            0x577b6b,
            633.0,
            0.79,
        )?,
        range(
            &[(0, 194), (290, 365), (620, 577), (940, 640), (1420, 838), (2560, 960)],
            22.0,
            34.0,
            0x244641,
            700.0,
            0.59,
        )?,
        range(
            &[
                (0, 1020),
                (860, 842),
                (1340, 792),
                (1750, 663),
                (2170, 486),
                (2560, 404),
            ],
            25.0,
            47.0,
            0x1b4741,
            872.0,
            0.77,
        )?,
        range(
            &[
                (0, 464),
                (310, 565),
                (640, 756),
                (887, 805),
                (1310, 950),
                (1980, 1150),
                (2560, 1150),
            ],
            28.0,
            86.0,
            0x143731,
            989.0,
            0.6,
        )?,
        range(
            &[
                (0, 1300),
                (660, 1230),
                (1425, 1080),
                (1550, 959),
                (1920, 935),
                (2250, 767),
                (2560, 690),
            ],
            25.0,
            128.0,
            0x0b2927,
            1140.0,
            0.44,
        )?,
    ])
}

#[derive(Default, Clone, Copy)]
struct Valley {
    color: Rgb,
    light: f32,
    mist: Rgb,
    fog: f32,
}

fn sky(x: f32, y: f32, cloud: f32, haze: f32) -> Valley {
    let light = glow(x, y, 1470.0, 402.0, 665.0, 375.0);
    let disc = (x - 1470.0).hypot(y - 366.0);
    let color = ink(0x122e2e)
        .mix(ink(0x94b292), clamp(y / 790.0 + cloud * 0.052))
        .mix(ink(0xf8ebb8), clamp(light * (0.95 + 0.07 * cloud)))
        .mix(ink(0xfffcdf), (-disc / 105.0).exp() * 0.42)
        .mix(ink(0xfffeed), clamp((49.0 - disc) / 2.0))
        .mix(ink(0xdfdfb4), clamp((haze + 0.5) * 0.16 * light));
    Valley {
        color,
        light,
        mist: ink(0x9fc1ae).mix(ink(0xf1eab7), glow(x, y, 1390.0, 535.0, 700.0, 550.0)),
        fog: 0.62 + 0.38 * (x / 802.0).sin(),
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 1703);
    let mut rand = Branches::new(1703);
    let mut cloud = field(&mut study, 4, 9, 7, 0.54)?;
    let mut haze = field(&mut study, 7, 49, 6, 0.54)?;
    let mut ranges = ranges(frame, &mut study, &mut rand)?;
    let ground = ridge(
        &mut study,
        &[(0, 970), (640, 1300), (1400, 1480), (2050, 1350), (2560, 1190)],
        26.0,
    )?;
    let foreground = forest(frame, &mut rand, &ground, 245.0, &GIANTS)?;
    let mut line = filled(frame.width, Valley::default())?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = y(frame, row);
        let cloud = cloud.row(row)?;
        let haze = haze.row(row)?;
        let foreground = foreground.row(row);
        for (col, v) in line.iter_mut().enumerate() {
            *v = sky(x(frame, col), y, cloud[col], haze[col]);
        }
        for range in &mut ranges {
            frame.check()?;
            let bank = range.bank.row(row)?;
            let trees = range.trees.row(row);
            for (col, v) in line.iter_mut().enumerate() {
                let pigment = (range.color + rgb(1, 1, 1) * (bank[col] * 2.7)).mix(ink(0xfff6c2), v.light * 0.65);
                let wisps = bell((y - range.level[col] + 39.0 * bank[col]) / 168.0);
                v.color = v
                    .color
                    .mix(pigment, unit(trees[col]))
                    .mix(v.mist, range.amount * wisps * v.fog);
            }
        }
        let shade = (y / HEIGHT).powi(5) * 0.92;
        for (col, v) in line.iter().enumerate() {
            let color = v
                .color
                .mix(ink(0x081f1d), unit(foreground[col]))
                .mix(ink(0x051311), shade);
            pixels.extend_from_slice(&grain(color, &mut study.rng));
        }
    }
    Some(pixels)
}
