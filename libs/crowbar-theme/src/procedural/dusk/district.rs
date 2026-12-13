// SPDX-License-Identifier: MIT

use super::{Drawing, Random, WIDTH};

pub(super) fn interpolate(grid: &[f64], x: f64) -> f64 {
    let pos = x / f64::from(WIDTH) * (grid.len() - 1) as f64;
    let i = (pos as usize).min(grid.len() - 2);
    grid[i] + (grid[i + 1] - grid[i]) * (pos - i as f64)
}

pub(super) fn district(
    draw: &mut Drawing<'_>,
    rng: &mut Random,
    base: i32,
    heights: &[f64],
    width: i32,
    tone: u32,
    power: f64,
) -> Option<()> {
    let mut x = -5;
    while x < WIDTH as i32 {
        draw.frame.check()?;
        let w = (f64::from(width) * (0.55 + 0.9 * rng.uniform())) as i32;
        let height = interpolate(heights, f64::from(x.max(0)));
        let top = base - (height * (0.36 + 0.74 * rng.uniform())) as i32;
        let shift = (-6.0 + 13.0 * rng.uniform()) as f32;
        let color = tone.to_be_bytes().map(|c| f32::from(c) + shift);
        let wall = u32::from_be_bytes(color.map(|c| c as u8));
        let edge = x + (f64::from(w) * (0.2 + 0.22 * rng.uniform())) as i32;
        draw.rect(x, top, x + w, base, wall)?;
        draw.rect(x, top, edge, base, wall + 0x0e0a10)?;
        if rng.uniform() < 0.48 {
            draw.rect(x + w / 5, top - w / 6, x + w * 3 / 4, top, wall)?;
        } else if w > 40 && rng.uniform() < 0.5 {
            draw.panel([(x, top), (x + w, top - w / 3), (x + w, top)], wall)?;
        }
        for _ in 0..rng.integer(0, 5) {
            let roof = x + rng.integer(0, w - 2);
            draw.rect(roof, top - rng.integer(2, 9), roof + rng.integer(1, 6), top, wall)?;
        }
        if rng.uniform() < 0.31 {
            let tip = top - (f64::from(w) * (0.32 + 0.76 * rng.uniform())) as i32;
            draw.rect(edge, tip, edge, top, wall)?;
            if w > 34 {
                draw.rect(edge, tip, edge + 1, tip + 1, 0xff897b)?;
            }
        }
        if power > 0.0 {
            let pitch = (width / 10).max(4);
            for col in (x + pitch..x + w - 1).step_by(pitch as usize) {
                draw.rect(col, top + 2, col, base, wall - 0x040404)?;
            }
            if w > 32 && rng.uniform() < 0.38 {
                draw.rect(x, top + 3, x + w, top + 3, 0xc5a2b7)?;
                draw.rect(x, top + 7, x + w, top + 7, 0x8e7c9f)?;
            }
            if w > 48 && rng.uniform() < 0.3 {
                draw.rect(edge, top + 2, edge, base, 0xb88ea0)?;
            }
            let thickness = ((pitch + 1) / 3).max(1);
            for y in (top + pitch..base).step_by((pitch + 2) as usize) {
                if rng.uniform() < 0.34 {
                    continue;
                }
                let office = [0xffbb94_u32, 0xffe5bb, 0xdad6ff, 0xaaaafc][rng.integer(0, 4) as usize].to_be_bytes();
                let lit = 0.09 + 0.55 * rng.uniform();
                for col in (x + 2..x + w - pitch).step_by(pitch as usize) {
                    if rng.uniform() < lit {
                        let amount = (0.16 + (power - 0.16) * rng.uniform()) as f32;
                        let lamp =
                            std::array::from_fn(|i| (color[i] + (f32::from(office[i]) - color[i]) * amount) as u8);
                        draw.rect(col, y, col + pitch / 2, y + thickness - 1, u32::from_be_bytes(lamp))?;
                    }
                }
            }
        }
        x += ((f64::from(w) * (0.72 + 0.4 * rng.uniform())) as i32).max(3);
    }
    Some(())
}
