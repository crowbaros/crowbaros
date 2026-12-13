// SPDX-License-Identifier: MIT

use super::{Frame, LAKE, Random, Rgb, WIDTH, Wash, bell, ease, gray, hex};

const RIDGES: [(u32, [u16; 11], f32, f32); 5] = [
    (
        0xac9f92,
        [537, 393, 446, 546, 559, 649, 489, 389, 458, 270, 312],
        184.0,
        0.39,
    ),
    (
        0x667d8c,
        [443, 487, 626, 667, 664, 597, 497, 544, 401, 446, 302],
        237.0,
        0.48,
    ),
    (
        0x4e7282,
        [438, 527, 520, 669, 685, 726, 791, 772, 612, 556, 465],
        197.0,
        0.63,
    ),
    (
        0x345563,
        [678, 655, 713, 756, 836, 723, 692, 663, 579, 647, 617],
        175.0,
        0.73,
    ),
    (
        0x264958,
        [570, 617, 701, 772, 840, 934, 930, 857, 750, 758, 694],
        210.0,
        0.9,
    ),
];

pub(super) struct Profile {
    heights: [f64; 11],
    layers: Vec<Vec<f64>>,
}

impl Profile {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random, heights: [u16; 11], scale: f64) -> Option<Self> {
        let mut layers = Vec::new();
        let scales = [(31, 19.0), (71, 12.0), (139, 7.0), (317, 4.0), (831, 2.0), (2513, 1.0)];
        layers.try_reserve_exact(scales.len()).ok()?;
        for (count, roughness) in scales {
            frame.check()?;
            let mut knots = Vec::new();
            knots.try_reserve_exact(count).ok()?;
            knots.extend((0..count).map(|_| rng.normal64() * (roughness * scale)));
            layers.push(knots);
        }
        Some(Self {
            heights: heights.map(f64::from),
            layers,
        })
    }

    pub(super) fn at(&self, x: f32) -> f32 {
        let interpolate = |points: &[f64]| {
            let p = f64::from(x) * (points.len() - 1) as f64 / f64::from(WIDTH);
            let i = (p as usize).min(points.len() - 2);
            points[i] + (points[i + 1] - points[i]) * (p - i as f64)
        };
        let mut edge = interpolate(&self.heights);
        for layer in &self.layers {
            edge += interpolate(layer);
        }
        edge as f32
    }

    pub(super) fn columns(&self, frame: &Frame<'_>) -> Option<Vec<f32>> {
        let mut columns = Vec::new();
        columns.try_reserve_exact(frame.width).ok()?;
        for col in 0..frame.width {
            if col % 1024 == 0 {
                frame.check()?;
            }
            columns.push(self.at(frame.x(col) * WIDTH));
        }
        Some(columns)
    }
}

struct Ridge {
    color: Rgb,
    depth: f32,
    density: f32,
    edge: Vec<f32>,
    pigment: Wash,
    texture: Wash,
}

pub(super) struct Hills(Vec<Ridge>);

impl Hills {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random) -> Option<Self> {
        let mut hills = Vec::new();
        hills.try_reserve_exact(RIDGES.len()).ok()?;
        for (color, heights, depth, density) in RIDGES {
            hills.push(Ridge {
                color: hex(color),
                depth,
                density,
                edge: Profile::new(frame, rng, heights, 1.0)?.columns(frame)?,
                pigment: Wash::new(frame, rng, 21, 17)?,
                texture: Wash::new(frame, rng, 137, 101)?,
            });
        }
        Some(Self(hills))
    }

    pub(super) fn shade(&self, mut color: Rgb, col: usize, x: f32, y: f32, mist: f32) -> Rgb {
        let shade = ease((LAKE - y) / 159.0);
        let fog = 0.33 * bell((y - LAKE + 18.0 * mist) / 127.0);
        for hill in &self.0 {
            let distance = y - hill.edge[col];
            if distance > -0.5 {
                let light = shade * bell((distance + 31.0 * mist) / hill.depth);
                let pigment = hill.color + gray(4.0 * hill.pigment.at(x, y) + 4.0 * hill.texture.at(x, y));
                let cover = ease(distance + 0.5) * hill.density * (0.12 + 0.88 * light);
                color = color.mix(pigment, cover);
            }
            color = color.mix(hex(0xfff3de), fog);
        }
        color
    }
}
