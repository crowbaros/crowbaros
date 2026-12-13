// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Pixel, Random, Texture, WIDTH, blend, draw, glow};

const FACES: [(f32, f32, f32); 7] = [
    (1710.0, 0.46, 0.4),
    (1560.0, 0.9, 0.25),
    (1210.0, 0.29, -0.84),
    (1138.0, 0.68, -0.6),
    (860.0, 0.44, -1.1),
    (794.0, 1.08, -0.1),
    (477.0, 0.52, 0.65),
];

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(90502);
    let x = frame.x(0) * WIDTH as f32 - 1940.0;
    let y = frame.y(0) * HEIGHT as f32 - 1210.0;
    let pitch = WIDTH as f32 / frame.full_width;
    let marks = (x.hypot(y) / pitch) as usize + 1;
    let mut tool = Vec::new();
    tool.try_reserve_exact(marks).ok()?;
    for i in 0..marks {
        if i % 1024 == 0 {
            frame.check()?;
        }
        tool.push(rng.normal());
    }
    let noise = Texture::new(frame, &mut rng, frame.width, frame.height)?;
    draw(frame, rng, Some(noise), |p| {
        let x = p.x - 1940.0;
        let y = p.y - 1210.0;
        let r = x.hypot(y);
        let brush = tool[(r / p.pitch) as usize] * 0.044 + 0.015 * p.texture;
        p.silver(steel(p, r, 2.0 * y.atan2(x), brush))
    })
}

fn steel(p: Pixel, r: f32, angle: f32, brush: f32) -> f32 {
    let reflection = (angle + 0.96).cos();
    let glint = glow(reflection - 1.0, 0.054) + 0.4 * glow(reflection + 1.0, 0.025);
    let mut light = 18.0 + 12.0 * glow(r - 1680.0, 440.0);
    let covered = FACES.partition_point(|&(radius, _, _)| radius - r >= 0.5 * p.pitch);
    for &(radius, level, roll) in &FACES[covered.saturating_sub(1)..] {
        let depth = radius - r;
        let amount = p.edge(depth);
        light *= 1.0 - 0.79 * glow(depth, 41.0) - 0.17 * glow(depth, 5.0);
        if amount > 0.0 {
            let mut face = 66.0 + 42.0 * (angle + roll).cos() + 88.0 * glint;
            face *= level * (1.0 + brush) * (1.0 - 0.44 * glow(depth, 83.0));
            face += (66.0 + 54.0 * reflection) * glow(depth - 4.0, 2.6);
            face += (27.0 + 14.0 * reflection) * glow(depth - 11.0, 1.0);
            light = blend(light, face, amount);
        }
    }
    light
}
