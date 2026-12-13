// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Noise, Pixel, Random, Texture, WIDTH, blend, draw, glow, smooth};

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(90500);
    let aggregate = Noise::<2, 2>::new(frame, &mut rng)?;
    let fine = Texture::new(frame, &mut rng, WIDTH, HEIGHT)?;
    let grit = Noise::<8, 8>::new(frame, &mut rng)?;
    let mottling = Noise::<64, 64>::new(frame, &mut rng)?;
    let streaks = Noise::<4, 150>::new(frame, &mut rng)?;
    let wash = Noise::<350, 400>::new(frame, &mut rng)?;
    let sky = Noise::<340, 110>::new(frame, &mut rng)?;
    draw(frame, rng, Some(fine), |p| {
        let pores = (aggregate.at(p) + 1.25).min(0.0);
        let grain = 0.06 * p.texture
            + 0.22 * pores
            + 0.04 * grit.at(p)
            + 0.045 * mottling.at(p)
            + 0.03 * streaks.at(p)
            + 0.045 * wash.at(p);
        let concrete = 1.0 + grain;
        let left = 485.0 - p.x;
        let right = p.x - 2760.0;
        let (d, level) = if left > right { (left, 26.0) } else { (right, 13.0) };
        let pier = (level + 16.0 * glow(d, 240.0)) * concrete;
        let light = if d >= 0.5 * p.pitch {
            pier
        } else {
            blend(stair(p, concrete, sky.at(p)), pier, p.edge(d))
        };
        p.silver(light + 26.0 * glow(d, 1.5))
    })
}

fn formwork(x: f32, y: f32) -> f32 {
    let u = x.rem_euclid(580.0);
    let v = y.rem_euclid(360.0);
    let joint = u.min(580.0 - u).min(v.min(360.0 - v));
    let tie_x = (u - 290.0).abs() - 192.0;
    let tie_y = (v - 180.0).abs() - 92.0;
    let hole = tie_x.hypot(tie_y);
    1.0 - 0.36 * glow(joint, 1.7) + 0.13 * glow(joint - 3.0, 1.4) - 0.68 * smooth(-1.0, 1.0, 6.0 - hole)
        + 0.32 * glow(hole - 7.0, 1.2) * tie_y / 7.0
}

fn opening(p: Pixel, concrete: f32, cloud: f32) -> f32 {
    let x = p.x - 1800.0;
    let y = p.y - 795.0;
    let distance = x.hypot(y) - 585.0;
    let cast = smooth(-29.0, 29.0, -y - 0.64 * x - 275.0);
    let mut wall = (35.0 + 42.0 * glow(x + 500.0, 990.0) + 46.0 * cast) * concrete;
    wall *= formwork(x + 290.0, y + 180.0);
    wall *= 1.0 - 0.63 * glow(x - 960.0, 380.0) - 0.6 * glow(x + 1360.0, 330.0);
    wall += 44.0 * glow(distance - 1.0, 1.8);
    let reveal = (73.0 + 0.095 * y - 0.036 * x) * concrete * (1.0 - 0.32 * glow(distance, 48.0));
    let sky = 205.0 + 0.066 * y + 3.0 * cloud;
    let inside = blend(reveal, sky, p.edge(553.0 - (x + 94.0).hypot(y + 28.0)));
    blend(wall, inside, p.edge(-distance))
}

fn stair(p: Pixel, concrete: f32, cloud: f32) -> f32 {
    let span = (2340.0 - p.x).max(0.0);
    let flight = 944.0 + 18.0 * (span / 30.0).ceil();
    let shade = 11.0 + 21.0 * glow(p.x - 1880.0, 920.0) * glow(p.y - flight, 350.0);
    let steps = shade * concrete + 28.0 * glow(p.y - flight, 2.0);
    if p.y - flight >= 0.5 * p.pitch {
        return steps;
    }
    let rail = 805.0 + 0.6 * span;
    let post = p.y > rail && ((p.x - 2250.0).rem_euclid(180.0) - 90.0).abs() < 2.0;
    let wall = if post { 29.0 } else { opening(p, concrete, cloud) };
    let railing = 19.0 + 50.0 * glow(p.y - rail + 3.0, 1.0);
    let light = blend(wall, railing, p.edge(4.0 - (p.y - rail).abs()));
    blend(light, steps, p.edge(p.y - flight))
}
