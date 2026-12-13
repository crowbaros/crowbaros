// SPDX-License-Identifier: MIT

use super::{Frame, field::filled};

const PRECISION: u32 = 1 << 24;
const STRIP: usize = 32;

struct BoxFilter {
    radius: usize,
    inner: u32,
    outer: u32,
}

impl BoxFilter {
    fn new(sigma: f32) -> Self {
        let variance = sigma * sigma / 3.0;
        let r = (((12.0 * variance + 1.0).sqrt() - 1.0) * 0.5).floor();
        let fraction = (2.0 * r + 1.0) * (r * (r + 1.0) - 3.0 * variance) / (6.0 * (variance - (r + 1.0).powi(2)));
        let radius = r as usize;
        let inner = (PRECISION as f32 / (2.0 * (r + fraction) + 1.0)) as u32;
        let outer = (PRECISION - (2 * radius as u32 + 1) * inner) / 2;
        Self { radius, inner, outer }
    }

    fn pass(&self, src: &[u8], dst: &mut [u8]) {
        let r = self.radius;
        let end = src.len() - 1;
        let mut sum = (r + 1) as u32 * u32::from(src[0]) + r.saturating_sub(end) as u32 * u32::from(src[end]);
        sum += src[1..=r.min(end)].iter().map(|&x| u32::from(x)).sum::<u32>();
        for (i, value) in dst.iter_mut().enumerate() {
            let left = u32::from(src[i.saturating_sub(r + 1)]);
            let right = u32::from(src[(i + r + 1).min(end)]);
            let total = sum * self.inner + (left + right) * self.outer;
            *value = ((total + PRECISION / 2) >> 24) as u8;
            sum = sum + right - u32::from(src[i.saturating_sub(r)]);
        }
    }

    fn blur(&self, line: &mut [u8], scratch: &mut [u8]) {
        let scratch = &mut scratch[..line.len()];
        self.pass(line, scratch);
        self.pass(scratch, line);
        self.pass(line, scratch);
        line.copy_from_slice(scratch);
    }
}

pub(super) fn bloom(frame: &Frame<'_>, mask: &mut [u8], radius: f32) -> Option<()> {
    let filter = BoxFilter::new(radius * frame.full_height);
    let mut scratch = filled(frame.width.max(frame.height), 0)?;
    for row in mask.chunks_exact_mut(frame.width) {
        frame.check()?;
        filter.blur(row, &mut scratch);
    }

    let mut strip = filled(STRIP * frame.height, 0)?;
    for start in (0..frame.width).step_by(STRIP) {
        frame.check()?;
        let count = STRIP.min(frame.width - start);
        let columns = &mut strip[..count * frame.height];
        for (y, row) in mask.chunks_exact(frame.width).enumerate() {
            for (column, &value) in columns.chunks_exact_mut(frame.height).zip(&row[start..start + count]) {
                column[y] = value;
            }
        }
        for column in columns.chunks_exact_mut(frame.height) {
            frame.check()?;
            filter.blur(column, &mut scratch);
        }
        for (y, row) in mask.chunks_exact_mut(frame.width).enumerate() {
            for (column, value) in columns.chunks_exact(frame.height).zip(&mut row[start..start + count]) {
                *value = column[y];
            }
        }
    }
    Some(())
}
