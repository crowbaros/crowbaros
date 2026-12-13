// SPDX-License-Identifier: MIT

use super::{
    Frame, Study, WIDTH,
    branches::Branches,
    filled,
    mask::{Coverage, Mask},
    x,
};

pub(super) type Tree = (f64, f64, f64);

pub(super) fn ridge(study: &mut Study<'_>, points: &[(u16, u16)], roughness: f32) -> Option<Vec<f32>> {
    let mut heights = study.profile_at(18, 8, 0.61, WIDTH as usize, WIDTH)?;
    for (i, height) in heights.iter_mut().enumerate() {
        let next = points.partition_point(|&(x, _)| usize::from(x) <= i);
        let (x0, y0) = points[next - 1];
        let (x1, y1) = points[next];
        let slope = (f64::from(y1) - f64::from(y0)) / f64::from(x1 - x0);
        *height = (f64::from(y0) + slope * (i as f64 - f64::from(x0))) as f32 + *height * roughness;
    }
    Some(heights)
}

pub(super) fn profile(frame: &Frame<'_>, heights: &[f32]) -> Option<Vec<f32>> {
    let mut line = filled(frame.width, 0.0)?;
    for (col, height) in line.iter_mut().enumerate() {
        let t = x(frame, col).clamp(0.0, WIDTH - 1.0);
        let left = t as usize;
        let right = (left + 1).min(heights.len() - 1);
        *height = heights[left] + (heights[right] - heights[left]) * t.fract();
    }
    Some(line)
}

pub(super) fn forest(
    frame: &Frame<'_>,
    rand: &mut Branches,
    ground: &[f32],
    height: f64,
    specimens: &[Tree],
) -> Option<Coverage> {
    let mut mask = Mask::new(frame)?;
    mask.ground(&profile(frame, ground)?)?;
    let mut x = -height / 5.0;
    while height > 0.0 && x < f64::from(WIDTH) + height / 5.0 {
        let y = f64::from(ground[(x as usize).min(ground.len() - 1)]);
        let h = height * rand.uniform(0.35, 1.52);
        fir(&mut mask, rand, (x, y + 0.06 * height, h))?;
        x += rand.uniform(0.023, 0.103) * height;
    }
    for &tree in specimens {
        fir(&mut mask, rand, tree)?;
    }
    mask.coverage(frame)
}

fn fir(mask: &mut Mask<'_>, rand: &mut Branches, (x, ground, height): Tree) -> Option<()> {
    mask.check()?;
    let lean = height * rand.uniform(-0.024, 0.024);
    let width = height * rand.uniform(0.079, 0.144);
    let top = ground - height;
    let trunk = (0.0065 * height).max(0.5);
    mask.polygon([(x - trunk, ground), (x + lean, top), (x + trunk, ground)], 255)?;
    if height > 180.0 {
        for i in 0..6 {
            let length = f64::from(i + 1) * 0.0021 * height;
            let start = (x + lean, top + length);
            let side = if i % 2 == 0 { 1.0 } else { -1.0 };
            let tip = (x + lean + side * length * 0.47, top + 0.74 * length);
            mask.stroke(start, tip, 1.0, 255)?;
        }
    }
    for side in [-1.0, 1.0] {
        let mut t = rand.uniform(0.005, 0.021);
        let end = rand.uniform(0.73, 0.99);
        while t < end {
            mask.check()?;
            let cx = x + lean * (1.0 - t);
            let cy = top + t * height;
            let span = width * t.powf(0.71) * rand.uniform(0.45, 1.27);
            let pitch = rand.uniform(-0.33, 0.31) + 0.94 * t - 0.34 * (1.0 - 3.0 * t).max(0.0);
            let depth = (0.028 * height).min(span * 0.51);
            let tip = (cx + side * span, cy + (pitch - 0.14) * span);
            let elbow = (cx + side * span * 0.69, cy + (pitch + 0.06) * span * 0.69);
            mask.polygon([(cx, cy - depth * 0.45), tip, elbow, (cx, cy + depth * 0.61)], 255)?;
            if height > 70.0 {
                for _ in 0..=(span / 0.95) as usize {
                    let u = rand.uniform(0.0, 1.0);
                    let px = cx + side * span * u;
                    let py = cy + span * u * (pitch + 0.23 - 0.37 * u * u);
                    let size = depth * (1.3 - u * 0.8) * rand.uniform(0.5, 1.4);
                    let dx = side * size * rand.uniform(0.08, 0.88);
                    let dy = size * rand.uniform(-0.54, 1.32);
                    mask.polygon(
                        [
                            (px, py),
                            (px + dx, py + dy),
                            (px - side * size * 0.32, py - size * 0.27),
                        ],
                        255,
                    )?;
                    if height > 300.0 {
                        for _ in 0..6 {
                            let v = rand.uniform(0.0, 1.0);
                            let (ax, ay) = (px + dx * v, py + dy * v);
                            let reach = size * rand.uniform(0.07, 0.35);
                            let end_x = ax + side * reach * rand.uniform(-0.3, 1.0);
                            let end_y = ay + reach * rand.uniform(-0.4, 1.4);
                            mask.stroke((ax, ay), (end_x, end_y), 1.0, 255)?;
                        }
                    }
                }
            }
            t += rand.uniform(0.009, 0.027) + 1.4 / height;
        }
    }
    Some(())
}
