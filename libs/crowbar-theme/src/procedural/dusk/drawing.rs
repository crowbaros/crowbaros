// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Pixel, Rgb, filled, hex, shape};

pub(super) struct Drawing<'a> {
    pub(super) frame: &'a Frame<'a>,
    pixels: &'a mut [Pixel],
    scale: f64,
    left: f64,
    top: f64,
}

impl<'a> Drawing<'a> {
    pub(super) fn new(frame: &'a Frame<'a>, pixels: &'a mut [Pixel]) -> Self {
        Self {
            frame,
            pixels,
            scale: f64::from(frame.full_height / HEIGHT),
            left: (f64::from(frame.full_width) - frame.width as f64) * 0.5,
            top: (f64::from(frame.full_height) - frame.height as f64) * 0.5,
        }
    }

    fn point<T: Into<f64>>(&self, (x, y): (T, T)) -> (i32, i32) {
        (
            (x.into() * self.scale - self.left).floor() as i32,
            (y.into() * self.scale - self.top).floor() as i32,
        )
    }

    pub(super) fn rect(&mut self, x: i32, y: i32, right: i32, bottom: i32, color: u32) -> Option<()> {
        let x0 = f64::from(x) * self.scale - self.left;
        let x1 = f64::from(right + 1) * self.scale - self.left;
        let start = x0 as usize;
        let end = (x1.ceil() as usize).min(self.frame.width);
        if start >= end {
            return Some(());
        }
        let y0 = f64::from(y) * self.scale - self.top;
        let y1 = f64::from(bottom + 1) * self.scale - self.top;
        let ink = hex(color);
        for row in y0 as usize..(y1.ceil() as usize).min(self.frame.height) {
            if row % 64 == 0 {
                self.frame.check()?;
            }
            let offset = row * self.frame.width;
            let line = &mut self.pixels[offset + start..offset + end];
            let height = y1.min(row as f64 + 1.0) - y0.max(row as f64);
            if height >= 1.0 && x0 <= start as f64 && x1 >= end as f64 {
                line.fill(ink.pixel(0.0));
            } else {
                for (i, pixel) in line.iter_mut().enumerate() {
                    let col = (start + i) as f64;
                    let width = x1.min(col + 1.0) - x0.max(col);
                    let coverage = (width * height) as f32;
                    let alpha = f32::from(pixel[3]);
                    *pixel = Rgb::read(pixel).mix(ink, coverage).pixel(0.0);
                    pixel[3] = (alpha + (255.0 - alpha) * coverage + 0.5) as u8;
                }
            }
        }
        Some(())
    }

    pub(super) fn line<T: Into<f64>>(&mut self, a: (T, T), b: (T, T), width: i32, color: u32) -> Option<()> {
        let (a, b) = (self.point(a), self.point(b));
        let width = (f64::from(width) * self.scale).round().max(1.0) as i32;
        shape::stroke(self.frame, self.pixels, a, b, width, hex(color).pixel(0.0))
    }

    pub(super) fn ellipse<T: Into<f64>>(&mut self, a: (T, T), b: (T, T), color: u32) -> Option<()> {
        let (x0, y0) = self.point(a);
        let (x1, y1) = self.point(b);
        let (w, h) = (x1 - x0, y1 - y0);
        let error =
            |&(x, y): &(i32, i32)| (i64::from(x * h).pow(2) + i64::from(y * w).pow(2) - i64::from(w * h).pow(2)).abs();
        let mut x = w;
        let mut y = h % 2;
        loop {
            let left = x0 + (w - x) / 2;
            let right = x1 - (w - x) / 2;
            self.span(y0 + (h - y) / 2, left, right, color);
            self.span(y1 - (h - y) / 2, left, right, color);
            if y == h {
                return Some(());
            }
            (x, y) = [(x - 2, y + 2), (x - 2, y), (x, y + 2)]
                .into_iter()
                .filter(|p| p.0 >= 0)
                .min_by_key(error)?;
        }
    }

    fn span(&mut self, y: i32, left: i32, right: i32, color: u32) {
        let start = left.max(0) as usize;
        let end = (right + 1).clamp(0, self.frame.width as i32) as usize;
        if start < end && (y as usize) < self.frame.height {
            let row = y as usize * self.frame.width;
            self.pixels[row + start..row + end].fill(hex(color).pixel(0.0));
        }
    }

    pub(super) fn panel<T: Into<f64>, const N: usize>(&mut self, points: [(T, T); N], color: u32) -> Option<()> {
        let points = points.map(|p| self.point(p));
        shape::fill_convex(self.frame, self.pixels, &points, hex(color).pixel(0.0))
    }

    pub(super) fn silhouette(&mut self, outline: &[(f64, f64)], color: u32) -> Option<()> {
        let mut points = filled(outline.len(), (0, 0))?;
        for (dst, &p) in points.iter_mut().zip(outline) {
            *dst = self.point(p);
        }
        let first = points.iter().map(|p| p.1).min()?.max(0);
        let last = points.iter().map(|p| p.1).max()?.min(self.frame.height as i32 - 1);
        let mut crossings = Vec::new();
        crossings.try_reserve_exact(points.len()).ok()?;
        for y in first..=last {
            if y % 16 == 0 {
                self.frame.check()?;
            }
            crossings.clear();
            let mut previous = *points.last()?;
            for &(x, end) in &points {
                let (x0, start) = previous;
                previous = (x, end);
                if start == y && end == y {
                    self.span(y, x0.min(x), x0.max(x), color);
                } else if (start > y) != (end > y) {
                    let slope = (x - x0) as f32 / (end - start) as f32;
                    crossings.push((x0 as f32 + slope * (y - start) as f32).round() as i32);
                }
            }
            crossings.sort_unstable();
            for &[left, right] in crossings.as_chunks::<2>().0 {
                self.span(y, left, right, color);
            }
        }
        Some(())
    }
}

fn lanczos(line: &[Pixel], stride: usize) -> Pixel {
    const WEIGHTS: [i32; 6] = [1872276, 568350, -279497, -142601, 63150, 15473];
    let mut sum = [1 << 21; 4];
    for (i, weight) in WEIGHTS.into_iter().enumerate() {
        let a = line[(5 - i) * stride];
        let b = line[(6 + i) * stride];
        for c in 0..4 {
            sum[c] += (i32::from(a[c]) + i32::from(b[c])) * weight;
        }
    }
    sum.map(|v| (v >> 22).clamp(0, 255) as u8)
}

fn extend_edges(frame: &Frame<'_>, band: &Frame<'_>, layer: &mut [Pixel], rows: std::ops::Range<usize>) {
    let side = 6_usize.saturating_sub((frame.full_width - frame.width as f32).round() as usize);
    let inset = (frame.full_height - frame.height as f32).round() as usize;
    let top = 6_usize.saturating_sub(inset + 2 * rows.start);
    let bottom = 6_usize.saturating_sub(inset + 2 * (frame.height - rows.end));
    let width = band.width;
    if side > 0 {
        for line in layer.chunks_exact_mut(width) {
            let left = line[side];
            let right = line[width - side - 1];
            line[..side].fill(left);
            line[width - side..].fill(right);
        }
    }
    for i in 0..top {
        layer.copy_within(top * width..(top + 1) * width, i * width);
    }
    let end = (band.height - bottom) * width;
    for i in 0..bottom {
        layer.copy_within(end - width..end, end + i * width);
    }
}

pub(super) fn detail(
    frame: &Frame<'_>,
    pixels: &mut [Pixel],
    range: std::ops::Range<f32>,
    draw: impl Fn(&mut Drawing<'_>) -> Option<()>,
) -> Option<()> {
    const BAND: usize = 64;
    let top = (frame.full_height - frame.height as f32) * 0.5;
    let scale = frame.full_height / HEIGHT;
    let first = (range.start * scale - top - 3.0) as usize;
    let end = ((range.end * scale - top + 3.0).ceil() as usize).min(frame.height);
    if first >= end {
        return Some(());
    }
    let mut band = Frame {
        width: 2 * (frame.width + 6),
        height: 2 * ((end - first).min(BAND) + 6),
        ..*frame
    };
    let mut layer = band.plane([0; 4])?;
    for start in (first..end).step_by(BAND) {
        let rows = (end - start).min(BAND);
        band.height = 2 * (rows + 6);
        let layer = &mut layer[..band.width * band.height];
        if start != first {
            for line in layer.chunks_exact_mut(band.width) {
                frame.check()?;
                line.fill([0; 4]);
            }
        }
        draw(&mut Drawing {
            frame: &band,
            pixels: layer,
            scale: f64::from(scale),
            left: f64::from(frame.full_width) - frame.width as f64 - 6.0,
            top: 2.0 * (f64::from(top) + start as f64) - 6.0,
        })?;
        extend_edges(frame, &band, layer, start..start + rows);
        for row in 0..band.height {
            frame.check()?;
            for col in 0..frame.width {
                let at = row * band.width + 2 * col + 1;
                layer[row * frame.width + col] = lanczos(&layer[at..], 1);
            }
        }
        for row in 0..rows {
            frame.check()?;
            for col in 0..frame.width {
                let at = (2 * row + 1) * frame.width + col;
                let overlay = lanczos(&layer[at..], frame.width);
                if overlay[3] != 0 {
                    let base = &mut pixels[(start + row) * frame.width + col];
                    let remaining = 255 - u16::from(overlay[3]);
                    for c in 0..3 {
                        let old = ((remaining * u16::from(base[c]) + 127) / 255) as u8;
                        base[c] = old.saturating_add(overlay[c].min(overlay[3]));
                    }
                }
            }
        }
    }
    Some(())
}
