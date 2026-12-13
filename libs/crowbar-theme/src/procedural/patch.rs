// SPDX-License-Identifier: MIT

use super::{Frame, bloom::bloom};
use std::ops::Range;

pub(super) struct Patch {
    cols: Range<usize>,
    rows: Range<usize>,
    pub(super) values: Vec<u8>,
}

impl Patch {
    pub(super) fn new(frame: &Frame<'_>, x: Range<f64>, y: Range<f64>) -> Option<Self> {
        let (x0, y0) = frame.project(x.start, y.start);
        let (x1, y1) = frame.project(x.end, y.end);
        let cols = (x0.floor() as usize).min(frame.width)..(x1.ceil() as usize).min(frame.width);
        let rows = (y0.floor() as usize).min(frame.height)..(y1.ceil() as usize).min(frame.height);
        let mut patch = Self {
            cols,
            rows,
            values: Vec::new(),
        };
        patch.values = patch.bounds(frame).plane(0)?;
        Some(patch)
    }

    pub(super) fn bounds<'a>(&self, frame: &Frame<'a>) -> Frame<'a> {
        Frame {
            width: self.cols.len(),
            height: self.rows.len(),
            ..*frame
        }
    }

    pub(super) fn local(&self, (x, y): (f64, f64)) -> (i32, i32) {
        (
            x.floor() as i32 - self.cols.start as i32,
            y.floor() as i32 - self.rows.start as i32,
        )
    }

    pub(super) fn index(&self, col: usize, row: usize) -> Option<usize> {
        (self.cols.contains(&col) && self.rows.contains(&row))
            .then(|| (row - self.rows.start) * self.cols.len() + col - self.cols.start)
    }

    pub(super) fn glow(&self, frame: &Frame<'_>, radius: f32) -> Option<Vec<u8>> {
        if self.values.is_empty() {
            return Some(Vec::new());
        }
        let bounds = self.bounds(frame);
        let mut glow = bounds.copy_mask(&self.values)?;
        bloom(&bounds, &mut glow, radius)?;
        Some(glow)
    }
}
