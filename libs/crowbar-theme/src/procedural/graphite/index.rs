// SPDX-License-Identifier: MIT

use super::{Frame, Noise, Pixel, Random, blend, draw, glow, smooth};

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(90504);
    let brush = Noise::<1, 54>::new(frame, &mut rng)?;
    draw(frame, rng, None, |p| {
        let x = p.x - 1600.0;
        let y = p.y - 870.0;
        let r = x.hypot(y);
        let grain = brush.at(p);
        let mut light = 18.0 + 20.0 * glow(x + 600.0, 1530.0) * glow(y + 810.0, 1320.0) + 1.4 * grain;
        if r > 340.0 + 0.5 * p.pitch {
            return p.silver(light);
        }
        let ring = ((x + y) / 402.0).clamp(-1.0, 1.0);
        light += (41.0 + 37.0 * ring) * glow(r - 296.0, 2.0);
        light -= 13.0 * glow(r - 282.0, 10.0);
        light = blend(light, 24.0 + 8.0 * glow(y - 240.0, 214.0) + grain, p.edge(274.0 - r));
        light += (42.0 - 38.0 * ring) * glow(r - 274.0, 1.5);
        light += ticks(p, r, x.atan2(-y));
        light += 43.0 * glow(r - 74.0, 1.3) - 11.0 * glow(r - 78.0, 3.0);
        light += 14.0 * glow(r, 58.0);
        let mut pixel = p.silver(light);
        let along = 0.5 * x - 0.8660254 * y;
        let across = 0.8660254 * x + 0.5 * y;
        let d = across.hypot(along - along.clamp(107.0, 197.0));
        let ink = 0.88 * p.edge(5.0 - d) + 0.12 * glow(d, 17.0);
        for (channel, ice) in pixel.iter_mut().zip([73.0, 215.0, 232.0]) {
            *channel = blend(f32::from(*channel), ice, ink) as u8;
        }
        pixel
    })
}

fn ticks(p: Pixel, r: f32, theta: f32) -> f32 {
    let divisions = (60.0 * theta).cos();
    let (start, light) = if (12.0 * theta).cos() > 0.999 {
        (211.0, 93.0)
    } else {
        (232.0, 35.0)
    };
    smooth(-0.06, 0.06, divisions - 0.91) * p.edge(r - start) * p.edge(247.0 - r) * light
}
