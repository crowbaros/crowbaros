// SPDX-License-Identifier: MIT

use super::super::shape::fill_convex;
use super::{Frame, HEIGHT, WIDTH};

pub(super) struct Facets<'a> {
    frame: Frame<'a>,
    values: Vec<u8>,
}

impl<'a> Facets<'a> {
    pub(super) fn new(frame: Frame<'a>) -> Option<Self> {
        let values = frame.plane(0)?;
        Some(Self { frame, values })
    }

    pub(super) fn plane<const N: usize>(&mut self, value: u8, points: [(u16, u16); N]) -> Option<()> {
        let vertices = points.map(|(x, y)| {
            let (col, row) = self
                .frame
                .project(f64::from(x) / f64::from(WIDTH), f64::from(y) / f64::from(HEIGHT));
            (col.round() as i32, row.round() as i32)
        });
        fill_convex(&self.frame, &mut self.values, &vertices, value)
    }

    pub(super) fn at(&self, col: usize, row: usize) -> u8 {
        self.values[row * self.frame.width + col]
    }
}
