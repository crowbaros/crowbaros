// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Ink, LAKE, Pen, Point, Random, WIDTH, cubic, transform, uniform};

fn boat((x, y): Point) -> Point {
    (1436.0 + x, 988.0 + y)
}

fn sail(pen: &mut Pen<'_>) -> Option<()> {
    let outline = [(-8.0, -144.0), (13.0, -126.0), (49.0, -77.0), (54.0, -35.0)].map(boat);
    let [top, a, b, tip] = outline;
    pen.path(top, &[[a, b, tip]], &[boat((-8.0, -17.0))], Ink::new(0xfff4d7, 1.0))?;
    for i in 1..=5 {
        let (x, y) = boat((-8.0, -135.0 + 21.0 * f64::from(i)));
        let mut start = 0.0;
        let mut end = 1.0;
        for _ in 0..20 {
            let t = f64::midpoint(start, end);
            let (u, v) = cubic(outline, t);
            if v < y - (u - x) * (16.0 / 66.0) {
                start = t;
            } else {
                end = t;
            }
        }
        pen.stroke((x, y), cubic(outline, end), 1.0, Ink::new(0xbd9b74, 0.63))?;
    }
    Some(())
}

fn skiff(pen: &mut Pen<'_>, rng: &mut Random) -> Option<()> {
    let hull = Ink::new(0x2b3737, 1.0);
    pen.path(
        boat((-85.0, -10.0)),
        &[[(-22.0, -1.0), (47.0, -2.0), (79.0, -13.0)].map(boat)],
        &[(62.0, 0.0), (-67.0, 1.0)].map(boat),
        hull,
    )?;
    pen.path(
        boat((-10.0, -151.0)),
        &[],
        &[(-7.8, -151.0), (-7.8, -2.0), (-10.0, -2.0)].map(boat),
        hull,
    )?;
    pen.stroke(boat((-64.0, -8.0)), boat((-9.0, -139.0)), 1.0, Ink::new(0x664c3b, 0.82))?;
    sail(pen)?;
    for i in 0..143 {
        let y = f64::from(i);
        let drift = rng.normal64() * (2.0 + y / 12.0);
        if i > 21 {
            let width = 31.0 * (1.0 - (y / 143.0).powi(2)).sqrt();
            pen.oval(
                boat((drift + width - 8.0, y)),
                (width, 0.8),
                Ink::new(0xfff4d7, uniform(rng, 0.05, 0.45)),
            )?;
        }
        pen.oval(
            boat((drift - 9.0, y)),
            (uniform(rng, 1.0, 5.0), 0.7),
            Ink::new(0x2b3737, 0.19),
        )?;
        let shadow = boat((rng.normal64() * 32.0, 3.0 + rng.exponential() * 11.0));
        pen.oval(shadow, (uniform(rng, 2.0, 24.0), 0.9), Ink::new(0x313e43, 0.24))?;
    }
    Some(())
}

pub(super) fn paint<'a>(frame: &'a Frame<'a>, rng: &mut Random) -> Option<(Pen<'a>, Pen<'a>)> {
    let mut water = Pen::new(frame, 0.0..f64::from(WIDTH), 820.0..f64::from(HEIGHT))?;
    for _ in 0..530 {
        frame.check()?;
        let x = uniform(rng, 0.0, f64::from(WIDTH));
        let y = f64::from(LAKE) + rng.exponential() * 163.0;
        let axes = (uniform(rng, 4.0, 56.0), uniform(rng, 0.35, 1.1));
        water.oval((x, y), axes, Ink::new(0xfffce6, uniform(rng, 0.15, 0.48)))?;
    }
    let mut birds = Pen::new(frame, 1340.0..1460.0, 350.0..420.0)?;
    for (x, y, size) in [(1368.0, 395.0, 8.0), (1396.0, 382.0, 12.0), (1434.0, 394.0, 9.0)] {
        frame.check()?;
        let p = transform((x, y), uniform(rng, -0.32, 0.32), (size, size));
        birds.path(
            p((-1.0, -0.36)),
            &[
                [p((-0.41, -0.4)), p((-0.22, -0.15)), p((0.0, 0.0))],
                [p((0.2, -0.25)), p((0.54, -0.54)), p((1.0, -0.47))],
                [p((0.5, -0.31)), p((0.26, -0.07)), p((0.0, 0.21))],
            ],
            &[],
            Ink::new(0x536264, 0.78),
        )?;
    }
    skiff(&mut water, rng)?;
    Some((water, birds))
}
