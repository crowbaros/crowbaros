// SPDX-License-Identifier: MIT

use super::{Frame, LEFT, Random, SCALE, TOP, hex};
use crate::procedural::porcelain::{
    index,
    ink::{Ink, Pen, Point, transform},
    uniform,
};

type Branch = [Point; 3];

fn scene((x, y): Point) -> Point {
    (LEFT + SCALE * x, TOP + SCALE * y)
}

fn branch([a, b, c]: Branch, t: f64) -> Point {
    let s = 1.0 - t;
    (
        s * s * a.0 + 2.0 * t * s * b.0 + t * t * c.0,
        s * s * a.1 + 2.0 * t * s * b.1 + t * t * c.1,
    )
}

fn sprig(pen: &mut Pen<'_>, rng: &mut Random, arc: Branch, weight: f64, count: usize) -> Option<()> {
    let [a, b, c] = arc;
    let mut previous = scene(a);
    let bark = Ink::new(0x574b37, 1.0);
    for n in 1..=25 {
        let t = f64::from(n) * 0.04;
        let point = scene(branch(arc, t));
        let width = SCALE * weight * (1.0 - 0.85 * t);
        let cap = (width * 0.5, width * 0.5);
        pen.stroke(previous, point, width, bark)?;
        pen.oval(previous, cap, bark)?;
        pen.oval(point, cap, bark)?;
        previous = point;
    }
    let colors = [0x213738, 0x344745, 0x515d4c, 0x75806a, 0x929478];
    for n in 0..count {
        let t = if n == 0 {
            1.0
        } else {
            (n as f64 + uniform(rng, -0.2, 0.2)) / count as f64
        };
        let dx = (1.0 - t) * (b.0 - a.0) + t * (c.0 - b.0);
        let dy = (1.0 - t) * (b.1 - a.1) + t * (c.1 - b.1);
        let mut angle = dy.atan2(dx);
        if n != 0 {
            let sign = if n % 2 == 0 { 1.0 } else { -1.0 };
            angle += sign * uniform(rng, 0.5, 1.65);
        }
        let length = uniform(rng, 37.0, 98.0) * (1.15 - 0.28 * t);
        let width = length * uniform(rng, 0.09, 0.27);
        let curve = uniform(rng, -0.27, 0.27) * length;
        let base = scene(branch(arc, t));
        let p = transform(base, angle, (length * SCALE, SCALE));
        let tip = p((1.0, 0.0));
        pen.path(
            base,
            &[
                [p((0.29, width + curve)), p((0.63, width)), tip],
                [p((0.72, -width)), p((0.24, curve - width)), base],
            ],
            &[],
            Ink::new(colors[index(rng, colors.len() as u32)?], 1.0),
        )?;
        pen.path(
            base,
            &[
                [p((0.25, curve)), p((0.61, 0.0)), tip],
                [p((0.73, width)), p((0.25, width + curve)), base],
            ],
            &[],
            Ink::new(0xefe3bb, uniform(rng, 0.09, 0.3)),
        )?;
    }
    Some(())
}

fn vine(pen: &mut Pen<'_>) -> Option<()> {
    let vine = [(1430.0, 909.0), (1585.0, 883.0), (1653.0, 763.0)];
    pen.path(
        scene(vine[0]),
        &[
            [(1503.0, 895.0), (1582.0, 872.0), vine[2]].map(scene),
            [(1588.0, 869.0), (1504.0, 900.0), vine[0]].map(scene),
        ],
        &[],
        Ink::new(0x204970, 0.78),
    )?;
    let leaves = [
        (-1.4, 92.0),
        (0.42, 104.0),
        (-1.27, 67.0),
        (0.2, 89.0),
        (-1.46, 83.0),
        (-0.11, 61.0),
        (-1.17, 47.0),
        (-0.18, 44.0),
    ];
    for (i, (angle, length)) in leaves.into_iter().enumerate() {
        let base = scene(branch(vine, 0.2 + i as f64 * 0.102));
        let p = transform(base, angle, (length * SCALE, length * SCALE));
        pen.path(
            base,
            &[
                [p((0.37, -0.33)), p((0.74, -0.03)), p((1.0, 0.0))],
                [p((0.52, -0.01)), p((0.68, 0.22)), base],
            ],
            &[],
            Ink::new(0x214669, 0.74),
        )?;
    }
    Some(())
}

fn oval(pen: &mut Pen<'_>, center: Point, axes: Point, ink: Ink) -> Option<()> {
    pen.oval(scene(center), (axes.0 * SCALE, axes.1 * SCALE), ink)
}

fn tea(pen: &mut Pen<'_>) -> Option<()> {
    let center = (1284.0, 972.0);
    oval(pen, center, (170.0, 28.0), Ink::new(0x424f51, 1.0))?;
    oval(pen, center, (168.0, 26.0), Ink::new(0xf8ead0, 1.0))?;
    pen.ellipse(scene(center), (164.0 * SCALE, 24.0 * SCALE), 0.0, |x, y| {
        let t = ((x + 0.8) * 1.7 + (y + 0.6) * 1.05) / (1.7 * 1.7 + 1.05 * 1.05);
        Ink::opaque(hex(0x877a61).mix(hex(0xfff7db), t.clamp(0.0, 1.0) as f32))
    })?;
    oval(pen, (1284.0, 979.0), (148.0, 16.0), Ink::new(0x91612d, 1.0))?;
    oval(pen, (1280.0, 980.0), (136.0, 14.0), Ink::new(0xb5843a, 1.0))?;
    oval(pen, (1215.0, 975.0), (35.0, 2.0), Ink::new(0xffe7a4, 0.65))
}

pub(super) fn paint<'a>(frame: &'a Frame<'a>, rng: &mut Random) -> Option<Pen<'a>> {
    let mut pen = Pen::new(frame, 800.0..1910.0, 180.0..1020.0)?;
    vine(&mut pen)?;
    oval(&mut pen, (1625.0, 590.0), (60.0, 11.0), Ink::new(0xfffdf0, 1.0))?;
    oval(&mut pen, (1625.0, 590.0), (55.0, 8.5), Ink::new(0x877e6c, 1.0))?;
    oval(&mut pen, (1619.0, 592.0), (48.0, 6.0), Ink::new(0x403c30, 1.0))?;
    let left = [(1625.0, 595.0), (1552.0, 397.0), (1275.0, 313.0)];
    let tall = [(1630.0, 595.0), (1677.0, 370.0), (1544.0, 202.0)];
    let right = [(1637.0, 595.0), (1781.0, 376.0), (2006.0, 393.0)];
    for (arc, weight, count) in [
        (left, 7.0, 0),
        ([branch(left, 0.58), (1346.0, 406.0), (1192.0, 491.0)], 3.0, 8),
        ([branch(left, 0.77), (1362.0, 302.0), (1342.0, 213.0)], 3.0, 6),
        ([left[2], (1165.0, 285.0), (1055.0, 341.0)], 1.8, 9),
        (tall, 5.0, 9),
        ([branch(tall, 0.44), (1689.0, 361.0), (1731.0, 254.0)], 3.0, 6),
        (right, 4.5, 11),
        ([branch(right, 0.55), (1844.0, 397.0), (1863.0, 332.0)], 2.5, 4),
    ] {
        frame.check()?;
        sprig(&mut pen, rng, arc, weight, count)?;
    }
    tea(&mut pen)?;
    Some(pen)
}
