// SPDX-License-Identifier: MIT

use super::{Field, Frame, Rgb, Study, bell, clamp, columns, filled, hex};

struct Faces<'a> {
    slope: Vec<f32>,
    offset: Field<'a>,
}

impl<'a> Faces<'a> {
    fn new(frame: &Frame<'_>, study: &mut Study<'a>, integral: &[f64], stride: f32) -> Option<Self> {
        let stride = (stride * frame.full_width / 2560.0).round().max(1.0) as usize;
        let mut slope = filled(integral.len() - 1, 0.0)?;
        for (i, value) in slope.iter_mut().enumerate() {
            if i % 2048 == 0 {
                frame.check()?;
            }
            let lo = i.saturating_sub(stride / 2);
            let hi = (i + stride.div_ceil(2)).min(integral.len() - 1);
            *value = ((integral[hi] - integral[lo]) / stride as f64) as f32;
        }
        let stride = stride as f32;
        let offset = study.field([(37, 13, stride * 0.74), (132, 65, stride * 0.17)])?;
        Some(Self { slope, offset })
    }

    fn row(&mut self, row: usize) -> Option<(&[f32], &[f32])> {
        Some((&self.slope, self.offset.row(row)?))
    }
}

fn interpolate(points: &[f64], x: f32) -> f64 {
    let at = f64::from(x) * (points.len() - 1) as f64;
    let i = (at as usize).min(points.len() - 2);
    points[i] + (points[i + 1] - points[i]) * (at - i as f64)
}

fn profile(frame: &Frame<'_>, study: &mut Study<'_>, points: &[f64], roughness: f64, width: usize) -> Option<Vec<f32>> {
    let x = |i: usize| (i as f32 + 0.5 + (frame.full_width - width as f32) * 0.5) / frame.full_width;
    let mut crest = filled(width, 0.0)?;
    for (i, height) in crest.iter_mut().enumerate() {
        *height = interpolate(points, x(i)) as f32;
    }
    let frequencies = [28, 61, 113, 239, 547, 1151, 2213];
    let mut grid = filled(*frequencies.last()?, 0.0)?;
    for n in frequencies {
        frame.check()?;
        let grid = &mut grid[..n];
        for point in &mut *grid {
            *point = study.rng.normal64();
        }
        let scale = roughness * (28.0 / n as f64).powf(0.76);
        for (i, height) in crest.iter_mut().enumerate() {
            if i % 2048 == 0 {
                frame.check()?;
            }
            *height = (f64::from(*height) + scale * interpolate(grid, x(i))) as f32;
        }
    }
    Some(crest)
}

fn integrated_slope(frame: &Frame<'_>, crest: &[f32]) -> Option<Vec<f64>> {
    let mut integral = filled(crest.len() + 1, 0.0)?;
    for i in 0..crest.len() {
        if i % 2048 == 0 {
            frame.check()?;
        }
        let a = i.saturating_sub(1);
        let b = (i + 1).min(crest.len() - 1);
        let gradient = (crest[b] - crest[a]) / (b - a).max(1) as f32;
        integral[i + 1] = integral[i] + f64::from(gradient * frame.full_width * 1.5);
    }
    Some(integral)
}

pub(super) struct Ridge<'a> {
    crest: Vec<f32>,
    inset: usize,
    top: f32,
    bottom: f32,
    sunlight: Vec<(f32, f32)>,
    faces: [Faces<'a>; 3],
    colors: [Rgb; 3],
}

impl<'a> Ridge<'a> {
    pub(super) fn new(
        frame: &Frame<'_>,
        study: &mut Study<'a>,
        points: &[f64],
        roughness: f64,
        colors: [u32; 3],
        cx: f32,
    ) -> Option<Self> {
        let inset = ((frame.full_width - frame.width as f32) * 0.5).round() as usize;
        let crest = profile(frame, study, points, roughness, frame.width + 2 * inset)?;
        let integral = integrated_slope(frame, &crest)?;
        let visible = &crest[inset..inset + frame.width];
        let top = visible.iter().copied().fold(f32::INFINITY, f32::min) - 0.5 / frame.full_height;
        let bottom = visible.iter().copied().fold(f32::NEG_INFINITY, f32::max) + 0.5 / frame.full_height;
        Some(Self {
            crest,
            inset,
            top,
            bottom,
            sunlight: columns(frame, |x| ((x - cx) * 5.0, bell((x - cx) / 0.22)))?,
            faces: [
                Faces::new(frame, study, &integral, 42.0)?,
                Faces::new(frame, study, &integral, 13.0)?,
                Faces::new(frame, study, &integral, 3.0)?,
            ],
            colors: colors.map(hex),
        })
    }

    fn paint(&mut self, frame: &Frame<'_>, row: usize, y: f32, line: &mut [Rgb]) -> Option<()> {
        if y <= self.top {
            return Some(());
        }
        frame.check()?;
        let [wide, medium, fine] = &mut self.faces;
        let faces = [(wide.row(row)?, 0.5), (medium.row(row)?, 0.3), (fine.row(row)?, 0.2)];
        let [shadow, haze, light] = self.colors;
        for (col, pixel) in line.iter_mut().enumerate() {
            let i = col + self.inset;
            let depth = y - self.crest[i];
            let opacity = clamp(depth * frame.full_height + 0.5);
            if opacity <= 0.0 {
                continue;
            }
            let (side, glow) = self.sunlight[col];
            let base = i as f32 + depth * side * frame.full_width * 0.24;
            let mut relief = 0.0;
            for ((slope, offset), weight) in faces {
                let at = ((base + offset[col]) as usize).min(slope.len() - 1);
                relief += weight * clamp(-side * slope[at]);
            }
            let visible = (-depth.max(0.0) * 20.0).exp();
            let face = shadow
                .mix(haze, clamp(depth / 0.18))
                .mix(light, visible * (0.19 * glow + relief * 0.22))
                .mix(light, 0.64 * glow * visible.powi(48));
            *pixel = if opacity >= 1.0 { face } else { pixel.mix(face, opacity) };
        }
        Some(())
    }
}

pub(super) fn paint(
    frame: &Frame<'_>,
    row: usize,
    y: f32,
    line: &mut [Rgb],
    layers: &mut [Ridge<'_>],
    behind: impl FnOnce(&mut [Rgb]) -> Option<()>,
) -> Option<()> {
    let first = if let Some(index) = layers.iter().rposition(|layer| y >= layer.bottom) {
        index
    } else {
        behind(line)?;
        0
    };
    for layer in &mut layers[first..] {
        layer.paint(frame, row, y, line)?;
    }
    Some(())
}
