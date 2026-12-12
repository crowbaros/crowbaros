// SPDX-License-Identifier: MIT
use std::sync::Arc;

use image::RgbaImage;
use tiny_skia::Point;

use super::document::{Mark, Picture, Shape};
use crate::capture::PixelRect;

#[derive(Clone, Copy)]
pub(super) struct Band {
    pub area: PixelRect,
    pub insert: bool,
    rows: bool,
}

impl Band {
    pub(super) fn new(crop: PixelRect, a: Point, b: Point, insert: bool) -> Option<Self> {
        let rows = (a.y - b.y).abs() >= (a.x - b.x).abs();
        let (a, b, offset, extent) = if rows {
            (a.y, b.y, crop.y, crop.height)
        } else {
            (a.x, b.x, crop.x, crop.width)
        };
        let start = (a.min(b).floor() as u32).max(offset);
        let end = (a.max(b).ceil() as u32).min(offset + extent);
        if (a - b).abs() < f32::EPSILON || end <= start || (!insert && end - start == extent) {
            return None;
        }
        let mut area = crop;
        if rows {
            area.y = start;
            area.height = end - start;
        } else {
            area.x = start;
            area.width = end - start;
        }
        Some(Self { area, insert, rows })
    }

    fn span(self) -> (u32, u32) {
        if self.rows {
            (self.area.y, self.area.height)
        } else {
            (self.area.x, self.area.width)
        }
    }

    fn map(self, mut p: Point) -> Point {
        let n = if self.rows { &mut p.y } else { &mut p.x };
        let (start, len) = self.span();
        if *n >= start as f32 {
            if self.insert {
                *n += len as f32;
            } else {
                *n -= (*n - start as f32).min(len as f32);
            }
        }
        p
    }

    fn adjust(self, mark: &mut Mark) -> bool {
        if matches!(mark.shape, Shape::Number(_) | Shape::Text { .. }) {
            let (start, len) = self.span();
            let n = if self.rows { mark.start.y } else { mark.start.x };
            if !self.insert && (start as f32..(start + len) as f32).contains(&n) {
                return false;
            }
            mark.translate(self.map(mark.start) - mark.start);
        } else {
            mark.transform(|p| self.map(p));
        }
        mark.drawable()
    }
}

#[derive(Clone)]
pub(super) struct Grid {
    columns: Vec<Option<u32>>,
    rows: Vec<Option<u32>>,
}

impl Grid {
    fn new(source: &RgbaImage) -> Self {
        Self {
            columns: (0..source.width()).map(Some).collect(),
            rows: (0..source.height()).map(Some).collect(),
        }
    }

    pub(super) fn pixels(&self, source: &RgbaImage, c: PixelRect) -> RgbaImage {
        let mut image = RgbaImage::new(c.width, c.height);
        let columns = &self.columns[c.x as usize..(c.x + c.width) as usize];
        let rows = &self.rows[c.y as usize..(c.y + c.height) as usize];
        let mut x = 0;
        for run in columns.chunk_by(|a, b| match (a, b) {
            (Some(a), Some(b)) => *a + 1 == *b,
            (None, None) => true,
            _ => false,
        }) {
            let len = 4 * run.len();
            if let Some(column) = run[0] {
                for (y, row) in rows.iter().enumerate() {
                    let Some(row) = row else { continue };
                    let start = 4 * (*row as usize * source.width() as usize + column as usize);
                    let to = 4 * y * c.width as usize + x;
                    image.as_mut()[to..to + len].copy_from_slice(&source.as_raw()[start..start + len]);
                }
            }
            x += len;
        }
        image
    }
}

impl Picture {
    pub(super) fn splice(&mut self, band: Band) -> bool {
        let (start, len) = band.span();
        let grid = Arc::make_mut(self.grid.get_or_insert_with(|| Arc::new(Grid::new(&self.source))));
        let (indices, extent, cross) = if band.rows {
            (&mut grid.rows, &mut self.crop.height, self.crop.width)
        } else {
            (&mut grid.columns, &mut self.crop.width, self.crop.height)
        };
        if band.insert {
            if indices.len() + len as usize > 32_768 || u64::from(*extent + len) * u64::from(cross) > 64 * 1024 * 1024 {
                return false;
            }
            indices.splice(start as usize..start as usize, std::iter::repeat_n(None, len as usize));
            *extent += len;
        } else {
            indices.drain(start as usize..(start + len) as usize);
            *extent -= len;
        }
        self.layers.retain_mut(|m| band.adjust(m));
        true
    }
}
