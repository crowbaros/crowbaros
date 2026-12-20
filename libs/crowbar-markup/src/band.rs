// SPDX-License-Identifier: MIT
use image::RgbaImage;
use tiny_skia::Point;

use crate::PixelRect;

#[derive(Clone, Copy)]
pub struct Band {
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

    pub fn span(self) -> (u32, u32) {
        if self.rows {
            (self.area.y, self.area.height)
        } else {
            (self.area.x, self.area.width)
        }
    }

    pub(super) fn map(self, mut p: Point) -> Point {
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

    pub(super) fn removes(self, point: Point) -> bool {
        let (start, len) = self.span();
        let n = if self.rows { point.y } else { point.x };
        !self.insert && (start as f32..(start + len) as f32).contains(&n)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Grid {
    pub(super) columns: Vec<Option<u32>>,
    pub(super) rows: Vec<Option<u32>>,
}

impl Grid {
    pub(super) fn new(source: &RgbaImage) -> Self {
        Self {
            columns: (0..source.width()).map(Some).collect(),
            rows: (0..source.height()).map(Some).collect(),
        }
    }

    pub(super) fn dimensions(&self) -> (u32, u32) {
        (self.columns.len() as u32, self.rows.len() as u32)
    }

    pub(super) fn source_bounds(&self, crop: PixelRect) -> Option<PixelRect> {
        fn span(indices: &[Option<u32>], offset: u32, length: u32) -> Option<(u32, u32)> {
            let mut source = indices
                .get(offset as usize..offset.checked_add(length)? as usize)?
                .iter()
                .flatten();
            let first = *source.next()?;
            let last = source.next_back().copied().unwrap_or(first);
            Some((first, last - first + 1))
        }
        let (x, width) = span(&self.columns, crop.x, crop.width)?;
        let (y, height) = span(&self.rows, crop.y, crop.height)?;
        Some(PixelRect { x, y, width, height })
    }

    pub(super) fn pixels(&self, source: &RgbaImage, c: PixelRect) -> RgbaImage {
        let mut image = RgbaImage::new(c.width, c.height);
        let pixels: &mut [u8] = &mut image;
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
                    pixels[to..to + len].copy_from_slice(&source.as_raw()[start..start + len]);
                }
            }
            x += len;
        }
        image
    }

    pub(super) fn splice(&mut self, band: Band, crop: &mut PixelRect) -> bool {
        let (start, len) = band.span();
        let (indices, extent, cross) = if band.rows {
            (&mut self.rows, &mut crop.height, self.columns.len())
        } else {
            (&mut self.columns, &mut crop.width, self.rows.len())
        };
        if band.insert {
            let total = indices.len() + len as usize;
            if total > 32_768 || total.saturating_mul(cross) > 64 * 1024 * 1024 {
                return false;
            }
            indices.splice(start as usize..start as usize, std::iter::repeat_n(None, len as usize));
            *extent += len;
        } else {
            indices.drain(start as usize..(start + len) as usize);
            *extent -= len;
        }
        true
    }
}
