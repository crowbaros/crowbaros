// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Noise, Random, Texture, blend, draw, glow};

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(90503);
    let threads = Noise::<76, 1>::new(frame, &mut rng)?;
    let brush = Texture::new(frame, &mut rng, frame.width, frame.height)?;
    draw(frame, rng, Some(brush), |p| {
        let seam = 0.8 * (p.x - 1790.0) + 0.6 * (p.y - 920.0);
        let linen = threads.at(p) + 0.75 * p.texture;
        let lower = 182.0 + 39.0 * glow(seam - 470.0, 600.0) - 58.0 * glow(seam, 290.0);
        let upper = 146.0 + 88.0 * glow(seam, 760.0) - 18.0 * p.y / HEIGHT as f32;
        let crease = 20.0 * glow(seam + 3.0, 3.0) - 54.0 * glow(seam - 2.0, 2.0);
        p.silver(blend(upper, lower, p.edge(seam)) + crease + 1.85 * linen)
    })
}
