// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Rgb, WIDTH};
use crate::procedural::{color::unit, field::filled};
use std::ops::Range;

const SUBROWS: usize = 16;

pub(super) type Point = (f64, f64);

#[derive(Clone, Copy)]
pub(super) struct Ink([u8; 4]);

impl Ink {
    pub(super) fn new(color: u32, alpha: f64) -> Self {
        let [_, r, g, b] = color.to_be_bytes();
        Self([r, g, b, 255].map(|c| ((f64::from(c) * alpha * 257.0).round() as u16 >> 8) as u8))
    }

    pub(super) fn opaque(color: Rgb) -> Self {
        Self(color.pixel(0.0))
    }

    fn over(self, pixel: &mut [u8; 4], area: f32) {
        let coverage = (area * (255.0 / SUBROWS as f32)).round() as u8;
        let scale = |c: u8, a: u32| (u32::from(c) * a + 127) / 255;
        let left = 255 - scale(self.0[3], u32::from(coverage));
        for (dst, src) in pixel.iter_mut().zip(self.0) {
            *dst = (scale(*dst, left) + scale(src, u32::from(coverage))) as u8;
        }
    }
}

struct Scanline<'a> {
    start: usize,
    areas: &'a mut [f32],
}

impl Scanline<'_> {
    fn span(&mut self, left: f64, right: f64) {
        let left = (left - self.start as f64).max(0.0);
        let right = (right - self.start as f64).min(self.areas.len() as f64);
        if left >= right {
            return;
        }
        let start = left as usize;
        for (i, area) in self.areas[start..right.ceil() as usize].iter_mut().enumerate() {
            let x = (start + i) as f64;
            *area += (right.min(x + 1.0) - left.max(x)) as f32;
        }
    }
}

pub(super) struct Pen<'a> {
    frame: &'a Frame<'a>,
    cols: Range<usize>,
    rows: Range<usize>,
    pixels: Vec<[u8; 4]>,
    scale: f64,
    areas: Vec<f32>,
}

impl<'a> Pen<'a> {
    pub(super) fn new(frame: &'a Frame<'a>, x: Range<f64>, y: Range<f64>) -> Option<Self> {
        let project = |a, b| frame.project(a / f64::from(WIDTH), b / f64::from(HEIGHT));
        let (x0, y0) = project(x.start, y.start);
        let (x1, y1) = project(x.end, y.end);
        let cols = (x0.floor() as usize).min(frame.width)..(x1.ceil() as usize).min(frame.width);
        let rows = (y0.floor() as usize).min(frame.height)..(y1.ceil() as usize).min(frame.height);
        let region = Frame {
            width: cols.len(),
            height: rows.len(),
            ..*frame
        };
        Some(Self {
            frame,
            cols,
            rows,
            pixels: region.plane([0; 4])?,
            scale: f64::from(frame.full_width) / f64::from(WIDTH),
            areas: filled(region.width, 0.0)?,
        })
    }

    pub(super) fn overlay(&self, col: usize, row: usize, color: Rgb) -> Rgb {
        if !self.cols.contains(&col) || !self.rows.contains(&row) {
            return color;
        }
        let pixel = &self.pixels[(row - self.rows.start) * self.cols.len() + col - self.cols.start];
        color * (1.0 - unit(pixel[3])) + Rgb::read(pixel)
    }

    fn project(&self, (x, y): Point) -> Point {
        self.frame.project(x / f64::from(WIDTH), y / f64::from(HEIGHT))
    }

    fn fill(
        &mut self,
        x: Range<f64>,
        y: Range<f64>,
        ink: impl Fn(f64, f64) -> Ink,
        mut spans: impl FnMut(f64, &mut Scanline<'_>),
    ) -> Option<()> {
        let left = (x.start.floor() as usize).max(self.cols.start);
        let right = (x.end.ceil() as usize).min(self.cols.end);
        if left >= right {
            return Some(());
        }
        let top = (y.start.floor() as usize).max(self.rows.start);
        let bottom = (y.end.ceil() as usize).min(self.rows.end);
        for row in top..bottom {
            self.frame.check()?;
            let mut line = Scanline {
                start: left,
                areas: &mut self.areas[..right - left],
            };
            line.areas.fill(0.0);
            for sub in 0..SUBROWS {
                spans(row as f64 + (sub as f64 + 0.5) / SUBROWS as f64, &mut line);
            }
            let start = (row - self.rows.start) * self.cols.len() + left - self.cols.start;
            for (i, &area) in line.areas.iter().enumerate() {
                if area > 0.0 {
                    ink((left + i) as f64 + 0.5, row as f64 + 0.5).over(&mut self.pixels[start + i], area);
                }
            }
        }
        Some(())
    }

    pub(super) fn oval(&mut self, center: Point, radii: Point, ink: Ink) -> Option<()> {
        self.ellipse(center, radii, 0.0, |_, _| ink)
    }

    pub(super) fn ellipse(
        &mut self,
        center: Point,
        radii: Point,
        angle: f64,
        ink: impl Fn(f64, f64) -> Ink,
    ) -> Option<()> {
        let (x, y) = self.project(center);
        let (rx, ry) = (radii.0 * self.scale, radii.1 * self.scale);
        let (sin, cos) = angle.sin_cos();
        let width = (rx * cos).hypot(ry * sin);
        let height = (rx * sin).hypot(ry * cos);
        let skew = sin * cos * (rx * rx - ry * ry) / height;
        self.fill(
            x - width..x + width,
            y - height..y + height,
            |u, v| {
                ink(
                    ((u - x) * cos + (v - y) * sin) / rx,
                    ((v - y) * cos - (u - x) * sin) / ry,
                )
            },
            |v, line| {
                let dy = (v - y) / height;
                if dy.abs() < 1.0 {
                    let mid = x + dy * skew;
                    let half = rx * ry / height * (1.0 - dy * dy).sqrt();
                    line.span(mid - half, mid + half);
                }
            },
        )
    }

    pub(super) fn path(&mut self, start: Point, curves: &[[Point; 3]], lines: &[Point], ink: Ink) -> Option<()> {
        let steps = (24.0 * self.scale.sqrt()).ceil() as usize;
        let mut points = Vec::new();
        points.try_reserve_exact(1 + curves.len() * steps + lines.len()).ok()?;
        points.push(self.project(start));
        let mut from = start;
        for &[a, b, end] in curves {
            for i in 1..=steps {
                let t = i as f64 / steps as f64;
                points.push(self.project(cubic([from, a, b, end], t)));
            }
            from = end;
        }
        points.extend(lines.iter().map(|&p| self.project(p)));
        let (mut left, mut top) = points[0];
        let (mut right, mut bottom) = (left, top);
        for &(x, y) in &points {
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        let mut crossings = Vec::new();
        crossings.try_reserve_exact(points.len()).ok()?;
        let last = *points.last()?;
        self.fill(
            left..right,
            top..bottom,
            |_, _| ink,
            |y, line| {
                crossings.clear();
                let mut prev = last;
                for &(x1, y1) in &points {
                    let (x0, y0) = prev;
                    if (y0 <= y) != (y1 <= y) {
                        crossings.push(x0 + (x1 - x0) * ((y - y0) / (y1 - y0)));
                    }
                    prev = (x1, y1);
                }
                crossings.sort_unstable_by(f64::total_cmp);
                for &[a, b] in crossings.as_chunks::<2>().0 {
                    line.span(a, b);
                }
            },
        )
    }

    pub(super) fn stroke(&mut self, from: Point, to: Point, width: f64, ink: Ink) -> Option<()> {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dx.hypot(dy);
        if length <= f64::EPSILON {
            return Some(());
        }
        let scale = 0.5 * width / length;
        let (x, y) = (-dy * scale, dx * scale);
        self.path(
            (from.0 + x, from.1 + y),
            &[],
            &[(to.0 + x, to.1 + y), (to.0 - x, to.1 - y), (from.0 - x, from.1 - y)],
            ink,
        )
    }
}

pub(super) fn transform(origin: Point, angle: f64, scale: Point) -> impl Fn(Point) -> Point {
    let (sin, cos) = angle.sin_cos();
    move |(x, y)| {
        (
            origin.0 + x * scale.0 * cos - y * scale.1 * sin,
            origin.1 + x * scale.0 * sin + y * scale.1 * cos,
        )
    }
}

pub(super) fn cubic([a, b, c, d]: [Point; 4], t: f64) -> Point {
    let s = 1.0 - t;
    let blend = |p, q, r, u| s * s * s * p + 3.0 * s * t * (s * q + t * r) + t * t * t * u;
    (blend(a.0, b.0, c.0, d.0), blend(a.1, b.1, c.1, d.1))
}
