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

    fn over(self, pixel: &mut [u8; 4], area: f32) {
        let coverage = (area * (255.0 / SUBROWS as f32)).round() as u32;
        let scale = |c: u8, a: u32| (u32::from(c) * a + 127) / 255;
        let left = 255 - scale(self.0[3], coverage);
        for (dst, src) in pixel.iter_mut().zip(self.0) {
            *dst = (scale(*dst, left) + scale(src, coverage)) as u8;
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
        for i in left as usize..right.ceil() as usize {
            self.areas[i] += (right.min(i as f64 + 1.0) - left.max(i as f64)) as f32;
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
        spans: impl Fn(f64, &mut Scanline<'_>),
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
        let (x, y) = self.project(center);
        let (rx, ry) = (radii.0 * self.scale, radii.1 * self.scale);
        self.fill(
            x - rx..x + rx,
            y - ry..y + ry,
            |_, _| ink,
            |v, line| {
                let dy = (v - y) / ry;
                if dy.abs() < 1.0 {
                    let half = rx * (1.0 - dy * dy).sqrt();
                    line.span(x - half, x + half);
                }
            },
        )
    }
}
