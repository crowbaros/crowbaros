// SPDX-License-Identifier: MIT

use super::super::super::field::filled;
use super::super::{Frame, HEIGHT, Random, Rgb, Study, WIDTH, clamp, glow, hex, layers, ramp, rgb, terrain::ridge, x};

struct Point {
    col: f32,
    row: f32,
    light: f32,
}

pub(super) struct Specks {
    points: Vec<Point>,
    line: Vec<f32>,
    radius: f32,
}

impl Specks {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random, cutoff: f32, brightness: f32) -> Option<Self> {
        let mut points = Vec::new();
        let scale = frame.full_height / HEIGHT;
        let radius = 0.5 * scale + 0.5;
        let intensity = brightness * scale.min(1.0).powi(2);
        for y in 0..HEIGHT as usize {
            frame.check()?;
            let row = (y as f32 + 0.5) * scale - (frame.full_height - frame.height as f32) * 0.5 - 0.5;
            for x in 0..WIDTH as usize {
                let value = rng.fraction();
                if value <= cutoff || row < -radius || row > frame.height as f32 + radius {
                    continue;
                }
                let col = (x as f32 + 0.5) * scale - (frame.full_width - frame.width as f32) * 0.5 - 0.5;
                if col >= -radius && col <= frame.width as f32 + radius {
                    points.try_reserve(1).ok()?;
                    points.push(Point {
                        col,
                        row,
                        light: (value - cutoff) * intensity,
                    });
                }
            }
        }
        Some(Self {
            points,
            line: filled(frame.width, 0.0)?,
            radius,
        })
    }

    pub(super) fn row(&mut self, row: usize) -> &[f32] {
        self.line.fill(0.0);
        let y = row as f32;
        let first = self.points.partition_point(|point| point.row < y - self.radius);
        for point in &self.points[first..] {
            if point.row > y + self.radius {
                break;
            }
            let start = (point.col - self.radius).ceil() as usize;
            let end = ((point.col + self.radius).ceil() as usize).min(self.line.len());
            for col in start..end {
                let distance = (point.col - col as f32).hypot(point.row - y);
                self.line[col] += point.light * clamp(self.radius - distance);
            }
        }
        &self.line
    }
}

pub(super) struct Sky {
    aurora: Vec<(f32, f32)>,
    land: [Vec<f32>; 3],
    stars: Specks,
}

impl Sky {
    pub(super) fn new(frame: &Frame<'_>, study: &mut Study<'_>) -> Option<Self> {
        let strip = Frame {
            height: 1,
            full_height: 1.0,
            ..*frame
        };
        let mut curtain = study.field_at(&strip, layers(14, 1, 3))?;
        let mut streak = study.field_at(&strip, layers(105, 1, 3))?;
        let curtain = curtain.row(0)?;
        let streak = streak.row(0)?;
        let mut aurora = filled(frame.width, (0.0, 0.0))?;
        for (col, value) in aurora.iter_mut().enumerate() {
            if col % 1024 == 0 {
                frame.check()?;
            }
            let x = x(frame, col);
            let top = 340.0 - 0.14 * x - 138.0 * (x / 415.0).cos() + curtain[col] * 6.0;
            *value = (top, 0.54 + streak[col] * 0.14);
        }
        let mut ridge_at = |y: u16| {
            ridge(
                frame,
                &mut study.rng,
                [(0, y - 60), (598, y + 33), (1754, y + 50), (2560, y - 46)],
                17.0,
            )
        };
        let land = [ridge_at(530)?, ridge_at(570)?, ridge_at(594)?];
        let stars = Specks::new(frame, &mut study.rng, 0.999, 198000.0)?;
        Some(Self { aurora, land, stars })
    }

    pub(super) fn draw(&mut self, frame: &Frame<'_>, row: usize, y: f32, line: &mut [Rgb]) {
        let stars = self.stars.row(row);
        let base = ramp(y / 663.0, &[0x060f24, 0x102b51, 0x20688d, 0x93dce6]);
        let opacity = 0.77 * clamp((632.0 - y) / 30.0);
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = x(frame, col);
            let mut sky = base.mix(hex(0xdcf8fe), 0.69 * glow(x, y, 925.0, 542.0, 792.0, 213.0));
            let (curtain, streak) = self.aurora[col];
            let veil = (-(y - curtain).abs() / if y < curtain { 130.0 } else { 13.0 }).exp();
            sky += hex(0x005b4d) * (veil * glow(x, y, 532.0, 108.0, 661.0, 446.0) * streak);
            for (land, color) in self.land.iter().zip([0x80b7ce, 0x417fa2, 0x224c79]) {
                if y > land[col] {
                    sky = sky.mix(hex(color), opacity);
                }
            }
            let haze = 0.7 * glow(x, y, 1240.0, 608.0, 1960.0, 28.0);
            *pixel = sky.mix(hex(0xaecddc), haze) + rgb(1, 1, 1) * (stars[col] * clamp(1.0 - y / 420.0));
        }
    }
}
