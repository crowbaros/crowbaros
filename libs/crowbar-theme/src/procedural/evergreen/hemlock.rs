// SPDX-License-Identifier: MIT

use super::{
    Frame, Study, WIDTH,
    branches::Branches,
    clamp, field, glow, grain, ink,
    mask::{Coverage, Mask},
    x, y,
};
use crate::procedural::color::unit;
use std::{
    f64::consts::PI,
    ops::{Add, Mul, Sub},
};

#[derive(Clone, Copy)]
struct Point(f64, f64);

impl Add for Point {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1)
    }
}

impl Sub for Point {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0, self.1 - rhs.1)
    }
}

impl Mul<f64> for Point {
    type Output = Self;

    fn mul(self, scale: f64) -> Self {
        Self(self.0 * scale, self.1 * scale)
    }
}

impl Point {
    fn xy(self) -> (f64, f64) {
        (self.0, self.1)
    }

    fn normal(self) -> Self {
        Self(-self.1, self.0)
    }

    fn length(self) -> f64 {
        self.0.hypot(self.1)
    }
}

fn curve([a, b, c]: [Point; 3], t: f64) -> Point {
    a * (1.0 - t).powi(2) + b * (2.0 * t * (1.0 - t)) + c * t.powi(2)
}

fn needle(mask: &mut Mask<'_>, root: Point, blade: Point, side: f64, pigment: u8) -> Option<()> {
    let mid = root + blade * 0.52 + blade.normal() * (0.15 * side);
    let steps = [0.0, 0.19, 0.43, 0.7, 0.91, 0.98, 1.0];
    let line = steps.map(|t| curve([root, mid, root + blade], t));
    let widths = [0.0, 0.58, 0.92, 1.0, 0.83, 0.41, 0.0];
    let edges: [_; 7] = std::array::from_fn(|i| {
        let offset = blade.normal() * (0.061 * widths[i]);
        [(line[i] + offset).xy(), (line[i] - offset).xy()]
    });
    for &[a, b] in edges.array_windows() {
        mask.polygon([a[0], b[0], b[1], a[1]], pigment)?;
    }
    for [a, b] in line[..5].array_windows() {
        mask.stroke(a.xy(), b.xy(), 1.0, (f64::from(pigment) * 0.78) as u8)?;
    }
    Some(())
}

fn stem(
    frame: &Frame<'_>,
    mask: &mut Mask<'_>,
    rand: &mut Branches,
    path: [Point; 3],
    width: f64,
    pigment: u8,
    size: f64,
) -> Option<()> {
    let mut previous = path[0];
    let count = 2 + ((path[2] - previous).length() / 7.0) as usize;
    for i in 1..=count {
        frame.check()?;
        let t = i as f64 / count as f64;
        let point = curve(path, t);
        let thickness = (width * 2.0 * (1.0 - t * 0.83)).floor() + 1.0;
        mask.stroke(previous.xy(), point.xy(), thickness * 0.5, pigment)?;
        if size > 0.0 && i > 1 {
            let segment = point - previous;
            let direction = segment * segment.length().max(f64::EPSILON).recip();
            for side in [-1.0, 1.0] {
                let root = point + direction * rand.uniform(-3.0, 3.0);
                let length = size * (0.65 + 0.33 * (t * PI).sin()) * rand.uniform(0.71, 1.12);
                let angle = side * (1.24 - 0.96 * t.powi(3)) * rand.uniform(0.79, 1.12);
                let blade = direction * (length * angle.cos()) + direction.normal() * (length * angle.sin());
                let ink = (f64::from(pigment) * rand.uniform(0.67, 1.0)) as u8;
                needle(mask, root, blade, side, ink)?;
            }
        }
        previous = point;
    }
    Some(())
}

fn shadow(frame: &Frame<'_>, rand: &mut Branches) -> Option<Vec<u8>> {
    let mut mask = Mask::new(frame)?;
    for (x, y, dx, dy) in [
        (0, 150, 880, 130),
        (100, 150, 414, 480),
        (370, 685, 350, 510),
        (102, 710, 244, 606),
    ] {
        let base = Point(f64::from(x), f64::from(y));
        let (dx, dy) = (f64::from(dx), f64::from(dy));
        let path = [base, base + Point(dx * 0.84, dy * 0.15), base + Point(dx, dy)];
        stem(frame, &mut mask, rand, path, 16.0, 210, 97.0)?;
    }
    mask.shadow(frame)
}

fn bough(frame: &Frame<'_>, rand: &mut Branches) -> Option<Coverage> {
    let mut mask = Mask::new(frame)?;
    let spine = [Point(-285.0, 280.0), Point(502.0, 983.0), Point(1342.0, 753.0)];
    stem(frame, &mut mask, rand, spine, 17.0, 246, 0.0)?;
    for (t, bend, end, size) in [
        (0.038, Point(135.0, 218.0), Point(38.0, 529.0), 72.0),
        (0.074, Point(81.0, 241.0), Point(220.0, 490.0), 81.0),
        (0.164, Point(221.0, 102.0), Point(272.0, 386.0), 78.0),
        (0.21, Point(230.0, -117.0), Point(470.0, -153.0), 65.0),
        (0.25, Point(265.0, -2.0), Point(491.0, 53.0), 65.0),
        (0.35, Point(219.0, 313.0), Point(429.0, 386.0), 76.0),
        (0.443, Point(190.0, 71.0), Point(382.0, 246.0), 59.0),
        (0.52, Point(107.0, -151.0), Point(329.0, -236.0), 72.0),
        (0.56, Point(170.0, -102.0), Point(358.0, -69.0), 67.0),
        (0.62, Point(245.0, 69.0), Point(289.0, 322.0), 75.0),
        (0.68, Point(78.0, 119.0), Point(310.0, 142.0), 57.0),
        (0.78, Point(97.0, -133.0), Point(346.0, -132.0), 64.0),
        (0.86, Point(161.0, -11.0), Point(351.0, 201.0), 59.0),
        (0.936, Point(216.0, -69.0), Point(379.0, 12.0), 55.0),
    ] {
        let base = curve(spine, t);
        let pigment = rand.uniform(195.0, 254.0) as u8;
        stem(
            frame,
            &mut mask,
            rand,
            [base, base + bend, base + end],
            5.0,
            pigment,
            size,
        )?;
    }
    mask.coverage(frame)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 8021);
    let mut rand = Branches::new(8021);
    let mut veil = field(&mut study, 4, 3, 6, 0.42)?;
    let shadow = shadow(frame, &mut rand)?;
    let bough = bough(frame, &mut rand)?;
    let mut pigment = field(&mut study, 11, 9, 5, 0.54)?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = y(frame, row);
        let veil = veil.row(row)?;
        let bough = bough.row(row);
        let pigment = pigment.row(row)?;
        for col in 0..frame.width {
            let x = x(frame, col);
            let i = row * frame.width + col;
            let light = 0.11 + 0.89 * glow(x, y, 1540.0, 541.0, 1370.0, 1070.0) + 0.035 * veil[col];
            let back = ink(0x97b2a4)
                .mix(ink(0xfaf7e4), clamp(light))
                .mix(ink(0x2f6957), f32::from(shadow[i]) / 740.0);
            let tone = 0.12 + 0.18 * pigment[col] + x / WIDTH * 0.45;
            let branch = ink(0x062721).mix(ink(0x839754), clamp(tone));
            pixels.extend_from_slice(&grain(back.mix(branch, unit(bough[col])), &mut study.rng));
        }
    }
    Some(pixels)
}
