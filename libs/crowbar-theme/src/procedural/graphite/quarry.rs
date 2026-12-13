// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Noise, Pixel, Random, WIDTH, blend, draw, glow, smooth};

const SHORE: f32 = 1155.0;
const RIDGES: [([u16; 9], u8); 6] = [
    ([660, 600, 780, 756, 819, 684, 501, 595, 478], 155),
    ([703, 855, 818, 946, 863, 833, 745, 684, 720], 135),
    ([470, 585, 702, 920, 1030, 926, 853, 736, 679], 100),
    ([1080, 1070, 1050, 1080, 948, 887, 659, 584, 344], 65),
    ([293, 625, 802, 940, 1094, 1136, 1162, 1200, 1300], 41),
    ([1370, 1300, 1270, 1210, 1139, 1079, 992, 779, 752], 21),
];

struct Ridge {
    heights: Vec<f64>,
    ink: f32,
    rock: Noise<12, 105>,
    cracks: Noise<4, 46>,
}

impl Ridge {
    fn face(&self, p: Pixel, depth: f32, fog: f32, index: f32) -> f32 {
        let rock = self.rock.at(p) + 0.6 * self.cracks.at(p);
        let mut face = self.ink + (1.5 + index) * rock * glow(depth, 217.0);
        face += 4.0 * fog * glow(depth - 280.0, 240.0);
        let haze = smooth(-190.0, 190.0, depth + 18.0 * fog - 175.0);
        face + (61.0 - index * 10.0) * haze
    }
}

fn profile(frame: &Frame<'_>, rng: &mut Random, peaks: [u16; 9]) -> Option<Vec<f64>> {
    let mut heights = Vec::new();
    heights.try_reserve_exact(frame.width).ok()?;
    heights.resize(frame.width, 0.0);
    let mut add = |knots: &[f64], pitch: usize, scale: f64| {
        for (col, height) in heights.iter_mut().enumerate() {
            if col % 1024 == 0 {
                frame.check()?;
            }
            let x = f64::from((frame.x(col) * WIDTH as f32 - 0.5).max(0.0));
            let i = x as usize / pitch;
            let slope = (knots[i + 1] - knots[i]) / pitch as f64;
            *height += scale * (knots[i] + slope * (x - (i * pitch) as f64));
        }
        Some(())
    };
    add(&peaks.map(f64::from), WIDTH / (peaks.len() - 1), 1.0)?;
    let mut knots = Vec::new();
    knots.try_reserve_exact(WIDTH + 1).ok()?;
    for pitch in [170, 88, 37, 18, 7, 3, 1] {
        frame.check()?;
        knots.clear();
        knots.extend((0..=WIDTH.div_ceil(pitch)).map(|_| rng.normal64()));
        add(&knots, pitch, (pitch as f64).powf(0.64))?;
    }
    Some(heights)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(90501);
    let sky = Noise::<540, 150>::new(frame, &mut rng)?;
    let clouds = Noise::<250, 25>::new(frame, &mut rng)?;
    let fog = Noise::<280, 69>::new(frame, &mut rng)?;
    let wisps = Noise::<110, 22>::new(frame, &mut rng)?;
    let mut ridges = Vec::new();
    ridges.try_reserve_exact(RIDGES.len()).ok()?;
    for (peaks, ink) in RIDGES {
        ridges.push(Ridge {
            heights: profile(frame, &mut rng, peaks)?,
            ink: f32::from(ink),
            rock: Noise::new(frame, &mut rng)?,
            cracks: Noise::new(frame, &mut rng)?,
        });
    }
    let mist = Noise::<246, 9>::new(frame, &mut rng)?;
    let waves = Noise::<45, 2>::new(frame, &mut rng)?;
    let ripples = Noise::<15, 1>::new(frame, &mut rng)?;
    let shore = |p: Pixel| {
        let fog = fog.at(p) + 0.4 * wisps.at(p);
        let first = ridges
            .iter()
            .rposition(|ridge| p.y - ridge.heights[p.col] as f32 >= 1.0);
        let mut light = 0.0;
        if first.is_none() {
            let sun = (p.x - 1420.0).hypot(p.y - 475.0);
            light = 148.0 + 0.075 * p.y + 14.0 * glow(sun, 770.0) + 9.0 * glow(sun, 180.0);
            light += 4.0 * sky.at(p) + 1.5 * clouds.at(p);
            light = blend(light, 253.0, smooth(-1.5, 1.5, 83.0 - sun));
        }
        for (i, ridge) in ridges.iter().enumerate().skip(first.unwrap_or(0)) {
            let depth = p.y - ridge.heights[p.col] as f32;
            if depth > -1.0 {
                light = blend(light, ridge.face(p, depth, fog, i as f32), smooth(-1.0, 1.0, depth));
            }
        }
        let veil = 0.36 * glow(p.y - SHORE + 14.0 + 12.0 * fog, 49.0) * glow(p.x - 1640.0, 775.0);
        blend(light, 152.0 + 7.0 * mist.at(p), veil)
    };
    draw(frame, rng, None, |p| {
        let water = p.y - SHORE;
        if water <= -1.5 {
            return p.silver(shore(p));
        }
        let waves = waves.at(p) + 0.4 * ripples.at(p);
        let reflection = SHORE - water + waves * (2.0 + water * 0.073);
        let row = (reflection / p.pitch - (frame.full_height - frame.height as f32) * 0.5) as usize;
        let row = row.min(frame.height - 1);
        let y = frame.y(row) * HEIGHT as f32;
        let mirrored = shore(Pixel { row, y, ..p });
        let mut lake = 60.0 + 0.51 * mirrored.min(208.0) - 0.088 * water + 3.0 * waves;
        lake += 24.0 * glow(p.x - 1420.0, (175.0 + waves * 28.0).max(12.0)) * glow(water, 380.0);
        if water < 1.5 {
            lake = blend(shore(p), lake, smooth(-1.5, 1.5, water));
        }
        p.silver(lake)
    })
}
