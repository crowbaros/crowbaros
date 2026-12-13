// SPDX-License-Identifier: MIT

use super::{Frame, Ink, LAKE, Pen, Point, Profile, Random, WIDTH, index, transform, uniform};

fn pine(pen: &mut Pen<'_>, rng: &mut Random, base: Point, height: f64) -> Option<()> {
    let angle = uniform(rng, -0.22, 0.09);
    let p = transform(base, angle, (height, height));
    let wood = Ink::new(0x183645, 1.0);
    pen.path(p((-0.025, 0.0)), &[], &[p((0.005, -1.0)), p((0.03, 0.0))], wood)?;
    let greens = [0x193845, 0x132f3e, 0x244956, 0x22424d];
    for i in 0..23 {
        let t = 0.18 + f64::from(i) * (0.82 / 22.0);
        let spread = (1.1 - t).powf(0.65);
        let dx = spread * uniform(rng, -0.35, 0.32);
        pen.stroke(p((0.0, -t + 0.03)), p((dx, -t)), 0.009 * height, wood)?;
        for _ in 0..27.min(3 + height as usize / 4) {
            let cx = dx + rng.normal64() * (0.089 * spread);
            let cy = -t + rng.normal64() * 0.025;
            let axes = (0.065 * spread * height, uniform(rng, 0.009, 0.034) * height);
            let needles = Ink::new(greens[index(rng, greens.len() as u32)?], 0.78);
            pen.ellipse(p((cx, cy)), axes, angle, |_, _| needles)?;
        }
    }
    Some(())
}

pub(super) fn paint<'a>(frame: &'a Frame<'a>, rng: &mut Random, shore: &Profile) -> Option<[Pen<'a>; 2]> {
    let mut west = Pen::new(frame, 0.0..512.0, 700.0..880.0)?;
    let mut east = Pen::new(frame, 1920.0..f64::from(WIDTH), 480.0..880.0)?;
    for _ in 0..1750 {
        frame.check()?;
        let x = index(rng, WIDTH as u32)?;
        let y = shore.at(x as f32 + 0.5);
        if y < LAKE - 9.0 {
            let height = uniform(rng, 5.0, 26.0);
            let pen = if x < WIDTH as usize / 2 { &mut west } else { &mut east };
            pine(pen, rng, (x as f64, f64::from(y + 5.0)), height)?;
        }
    }
    for (x, height) in [(2071, 79.0), (2111, 122.0), (2156, 83.0), (2303, 65.0), (2407, 105.0)] {
        frame.check()?;
        let y = shore.at(x as f32 + 0.5);
        pine(&mut east, rng, (f64::from(x), f64::from(y + 10.0)), height)?;
    }
    Some([west, east])
}
