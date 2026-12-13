// SPDX-License-Identifier: MIT

use super::super::field::filled;
use super::{Field, Frame, Random, WIDTH, x};

pub(super) fn profile(points: &[(f64, f64)], x: f64) -> f64 {
    let i = points.partition_point(|&(at, _)| at < x);
    if i == 0 {
        return points[0].1;
    }
    let (start, a) = points[i - 1];
    if i == points.len() {
        return a;
    }
    let (end, b) = points[i];
    a + (b - a) / (end - start) * (x - start)
}

pub(super) fn ridge<const N: usize>(
    frame: &Frame<'_>,
    rng: &mut Random,
    points: [(u16, u16); N],
    mut roughness: f64,
) -> Option<Vec<f32>> {
    let points = points.map(|(x, y)| (f64::from(x), f64::from(y)));
    let mut heights = filled(frame.width, 0.0)?;
    for (col, height) in heights.iter_mut().enumerate() {
        if col % 1024 == 0 {
            frame.check()?;
        }
        *height = profile(&points, f64::from(x(frame, col)));
    }
    let mut knots = filled(1070, 0.0)?;
    for count in [24, 55, 121, 262, 532, 1070] {
        frame.check()?;
        for value in &mut knots[..count] {
            *value = rng.normal64() * roughness;
        }
        let factor = (count - 1) as f64 / f64::from(WIDTH);
        for (col, height) in heights.iter_mut().enumerate() {
            if col % 2048 == 0 {
                frame.check()?;
            }
            let t = f64::from(x(frame, col).max(0.0)) * factor;
            let i = (t as usize).min(count - 2);
            *height += knots[i] + (knots[i + 1] - knots[i]) * (t - i as f64);
        }
        roughness *= 0.60;
    }
    let mut peaks = filled(frame.width, 0.0)?;
    for (peak, height) in peaks.iter_mut().zip(heights) {
        *peak = height as f32;
    }
    Some(peaks)
}

pub(super) fn full_columns<'a>(frame: &Frame<'a>) -> Frame<'a> {
    let inset = ((frame.full_width - frame.width as f32) * 0.5) as usize;
    Frame {
        width: frame.width + inset * 2,
        ..*frame
    }
}

pub(super) fn shear(frame: &Frame<'_>, field: &mut Field<'_>, row: usize, positions: &mut [f32]) -> Option<()> {
    let scale = frame.full_width / WIDTH;
    let inset = (frame.full_width - frame.width as f32) * 0.5;
    let mut start = frame.width - 1;
    let mut end = 0;
    for x in &mut *positions {
        *x = ((*x + 0.5) * scale - 0.5 - inset).clamp(0.0, (frame.width - 1) as f32);
        start = start.min(*x as usize);
        end = end.max(*x as usize + 2);
    }
    let values = field.span(row, start..end.min(frame.width))?;
    for x in positions {
        let left = *x as usize;
        let i = left - start;
        let a = values[i];
        let b = values[(i + 1).min(values.len() - 1)];
        *x = a + (b - a) * (*x - left as f32);
    }
    Some(())
}
