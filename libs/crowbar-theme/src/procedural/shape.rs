// SPDX-License-Identifier: MIT

use super::Frame;

pub(super) fn fill_convex<T: Copy>(frame: &Frame<'_>, pixels: &mut [T], points: &[(i32, i32)], value: T) -> Option<()> {
    if points.iter().all(|&(x, _)| x < 0) || points.iter().all(|&(x, _)| x >= frame.width as i32) {
        return Some(());
    }
    let first = points.iter().map(|&(_, y)| y).min()?.max(0);
    let last = points.iter().map(|&(_, y)| y).max()?.min(frame.height as i32 - 1);
    for y in first..=last {
        if y % 64 == 0 {
            frame.check()?;
        }
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut previous = *points.last()?;
        for &(x1, y1) in points {
            let (x0, y0) = previous;
            previous = (x1, y1);
            if y < y0.min(y1) || y > y0.max(y1) {
                continue;
            }
            if y0 == y1 {
                left = left.min(x0.min(x1) as f32);
                right = right.max(x0.max(x1) as f32);
            } else {
                let slope = (x1 - x0) as f32 / (y1 - y0) as f32;
                let x = x0 as f32 + (y - y0) as f32 * slope;
                left = left.min(x);
                right = right.max(x);
            }
        }
        let start = (left + 0.5).floor() as usize;
        let end = ((right + 0.5).ceil() as usize).min(frame.width);
        if start < end {
            let row = y as usize * frame.width;
            pixels[row + start..row + end].fill(value);
        }
    }
    Some(())
}

pub(super) fn stroke<T: Copy>(
    frame: &Frame<'_>,
    pixels: &mut [T],
    start: (i32, i32),
    end: (i32, i32),
    width: i32,
    value: T,
) -> Option<()> {
    let (x0, y0) = start;
    let (x1, y1) = end;
    let (dx, dy) = (x1 - x0, y1 - y0);
    let steps = dx.abs().max(dy.abs());
    if width > 1 && steps > 0 {
        let length = (dx as f32).hypot(dy as f32);
        let offset = |n: i32, d: i32| (n as f32 * d as f32 / length).round() as i32;
        let near = (width - 1) / 2;
        let far = width / 2;
        let (ax, ay) = (offset(far, dy), -offset(near, dx));
        let (bx, by) = (-offset(near, dy), offset(far, dx));
        let corners = [
            (x0 + ax, y0 + ay),
            (x0 + bx, y0 + by),
            (x1 + bx, y1 + by),
            (x1 + ax, y1 + ay),
        ];
        return fill_convex(frame, pixels, &corners, value);
    }
    for i in 0..=steps {
        let x = x0 + (dx as f32 * i as f32 / steps.max(1) as f32).round() as i32;
        let y = y0 + (dy as f32 * i as f32 / steps.max(1) as f32).round() as i32;
        if (x as usize) < frame.width && (y as usize) < frame.height {
            pixels[y as usize * frame.width + x as usize] = value;
        }
    }
    Some(())
}
