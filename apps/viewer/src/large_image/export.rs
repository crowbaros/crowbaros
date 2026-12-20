// SPDX-License-Identifier: MIT
use super::{Original, Reader, geometry, project};
use crate::vips;
use crowbar_markup::{Picture, PixelRect};
use image::{Pixel, RgbaImage, metadata::Orientation};
use std::{
    fs::File,
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const LIMIT: &str = "This copy would exceed the export budget. Select a smaller area.";
const CANCELLED: &str = "Saving the picture was cancelled.";
const BAND_PIXELS: u32 = 4_000_000;
const MAX_BYTES: u64 = 512 << 20;

struct Writer<'a, W> {
    output: W,
    remaining: u64,
    until: Instant,
    cancelled: &'a AtomicBool,
}

impl<W: Write> Write for Writer<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other(CANCELLED));
        }
        if buf.len() as u64 > self.remaining || Instant::now() >= self.until {
            return Err(io::Error::other(LIMIT));
        }
        let written = self.output.write(buf)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[derive(Clone, Copy)]
struct Run {
    start: u32,
    end: u32,
    source: Option<u32>,
    origin: u32,
    ink: u32,
    cells: u32,
}

struct Axis {
    runs: Vec<Run>,
    length: u32,
    preview: u32,
    native: u32,
}

impl Axis {
    fn new(offset: u32, len: u32, preview: u32, native: u32, grid: Option<&[Option<u32>]>) -> Result<Self, String> {
        let mut runs = Vec::new();
        let mut length = 0_u32;
        let mut ink = 0;
        let mut push = |pos: Option<u32>, cells: u32| -> Result<(), String> {
            let origin = pos.unwrap_or_default();
            let (left, width) = geometry::span(origin, cells, preview, native).ok_or(LIMIT)?;
            let end = length.checked_add(width).ok_or(LIMIT)?;
            runs.push(Run {
                start: length,
                end,
                source: pos.map(|_| left),
                origin,
                ink,
                cells,
            });
            length = end;
            ink += cells;
            Ok(())
        };
        if let Some(indices) = grid {
            let range = indices
                .get(offset as usize..offset.checked_add(len).ok_or(LIMIT)? as usize)
                .ok_or(LIMIT)?;
            for run in range.chunk_by(|a, b| match (a, b) {
                (Some(a), Some(b)) => a.checked_add(1) == Some(*b),
                (None, None) => true,
                _ => false,
            }) {
                push(run[0], run.len() as u32)?;
            }
        } else {
            push(Some(offset), len)?;
        }
        Ok(Self {
            runs,
            length,
            preview,
            native,
        })
    }

    fn narrow(&mut self, origin: u32, length: u32) -> Result<(), String> {
        let [run] = self.runs.as_mut_slice() else {
            return Err(LIMIT.into());
        };
        let offset = origin.checked_sub(run.source.ok_or(LIMIT)?).ok_or(LIMIT)?;
        if length == 0 || length > self.length.saturating_sub(offset) {
            return Err(LIMIT.into());
        }
        run.source = Some(origin);
        run.end = length;
        self.length = length;
        Ok(())
    }

    fn coverage(&self, run: &Run, at: u32) -> [u32; 2] {
        let pixel = run.source.unwrap_or_default() + (at - run.start);
        let first = u64::from(pixel) * u64::from(self.preview) / u64::from(self.native);
        let end = ((u64::from(pixel) + 1) * u64::from(self.preview)).div_ceil(u64::from(self.native));
        let cell = |i: u64| run.ink + (i as u32).saturating_sub(run.origin).min(run.cells - 1);
        [cell(first), cell(end - 1)]
    }
}

struct Plan {
    columns: Axis,
    rows: Axis,
    ink: Option<Arc<RgbaImage>>,
}

impl Plan {
    fn new(source: &Original, picture: &Picture, native: Option<PixelRect>) -> Result<Self, String> {
        let crop = picture.crop;
        let extent = picture.extent();
        if !crop.fits_inside(extent.width, extent.height) {
            return Err("Choose an area inside the picture.".into());
        }
        let grid = picture.source_grid();
        let (w, h) = source.dimensions();
        let mut columns = Axis::new(
            crop.x,
            crop.width,
            picture.source.width(),
            w,
            grid.as_ref().map(|g| g.columns),
        )?;
        let mut rows = Axis::new(
            crop.y,
            crop.height,
            picture.source.height(),
            h,
            grid.as_ref().map(|g| g.rows),
        )?;
        if let Some(rect) = native {
            columns.narrow(rect.x, rect.width)?;
            rows.narrow(rect.y, rect.height)?;
        }
        if columns.runs.len() * rows.runs.len() > 256 || columns.length > BAND_PIXELS {
            return Err(LIMIT.into());
        }
        let ink = if picture.layers.is_empty() {
            None
        } else {
            let mut layer = picture.clone();
            layer.source = Arc::new(RgbaImage::new(picture.source.width(), picture.source.height()));
            Some(layer.render().map_err(|e| e.to_string())?)
        };
        Ok(Self { columns, rows, ink })
    }

    fn write(&self, original: &Original, output: impl Write, cancelled: &Arc<AtomicBool>) -> Result<(), String> {
        let width = self.columns.length;
        let height = self.rows.length;
        let until = Instant::now() + Duration::from_secs(90);
        let writer = Writer {
            output,
            remaining: MAX_BYTES,
            until,
            cancelled,
        };
        let mut encoder = png::Encoder::new(writer, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        let mut png = writer.stream_writer().map_err(|e| e.to_string())?;
        self.render(original, cancelled, until, |_, band| {
            png.write_all(band.as_raw()).map_err(|e| e.to_string())
        })?;
        png.finish().map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())
    }

    fn contiguous<'a>(&self, original: &'a Original, row: &Run, y: u32) -> Option<(&'a File, PixelRect)> {
        let Reader::Picture { file, bitmap: None, .. } = &original.source.reader else {
            return None;
        };
        let [column] = self.columns.runs.as_slice() else {
            return None;
        };
        let width = self.columns.length;
        let rect = PixelRect {
            x: column.source?,
            y: row.source? + (y - row.start),
            width,
            height: (row.end - y).min((vips::STREAM_PIXELS / u64::from(width)) as u32),
        };
        if original.orientation() != Orientation::NoTransforms && rect != super::full(original.dimensions()) {
            return None;
        }
        Some((file, rect))
    }

    fn render(
        &self,
        original: &Original,
        cancelled: &Arc<AtomicBool>,
        until: Instant,
        mut accept: impl FnMut(u32, RgbaImage) -> Result<(), String>,
    ) -> Result<(), String> {
        let width = self.columns.length;
        let lines = (BAND_PIXELS / width).min(16_384);
        for row in &self.rows.runs {
            let mut y = row.start;
            while y < row.end {
                original.source.check(cancelled)?;
                if Instant::now() >= until {
                    return Err(LIMIT.into());
                }
                if row.end - y > lines
                    && let Some((file, rect)) = self.contiguous(original, row, y)
                {
                    let (w, h) = original.dimensions();
                    if !rect.fits_inside(w, h) {
                        return Err(LIMIT.into());
                    }
                    vips::read_bands(
                        file,
                        rect,
                        original.orientation(),
                        lines,
                        cancelled,
                        |offset, mut band| {
                            if Instant::now() >= until {
                                return Err(LIMIT.into());
                            }
                            self.overlay(&mut band, row, y + offset);
                            accept(y + offset, band)
                        },
                    )?;
                    y += rect.height;
                    continue;
                }
                let count = lines.min(row.end - y);
                let mut band = RgbaImage::new(width, count);
                for column in &self.columns.runs {
                    let (Some(left), Some(top)) = (column.source, row.source) else {
                        continue;
                    };
                    let mut x = column.start;
                    while x < column.end {
                        if Instant::now() >= until {
                            return Err(LIMIT.into());
                        }
                        let span = (column.end - x).min(16_384);
                        let rect = PixelRect {
                            x: left + (x - column.start),
                            y: top + (y - row.start),
                            width: span,
                            height: count,
                        };
                        let part = original.region(rect, (span, count), cancelled)?;
                        image::GenericImage::copy_from(&mut band, &part, x, 0).map_err(|e| e.to_string())?;
                        x += span;
                    }
                }
                self.overlay(&mut band, row, y);
                accept(y, band)?;
                y += count;
            }
        }
        original.source.check(cancelled)
    }

    fn overlay(&self, pixels: &mut RgbaImage, row: &Run, top: u32) {
        let Some(ink) = &self.ink else { return };
        for (i, mut line) in pixels.rows_mut().enumerate() {
            let [a, b] = self.rows.coverage(row, top + i as u32);
            for column in &self.columns.runs {
                for x in column.start..column.end {
                    let Some(pixel) = line.next() else { return };
                    let [l, r] = self.columns.coverage(column, x);
                    let mut mark = ink[(l, a)];
                    for point in [(r, a), (l, b), (r, b)] {
                        let candidate = ink[point];
                        if candidate[3] > mark[3] {
                            mark = candidate;
                        }
                    }
                    if mark[3] > 0 {
                        pixel.blend(&mark);
                    }
                }
            }
        }
    }
}

impl Original {
    pub(crate) fn write_png(
        &self,
        picture: &Picture,
        native: Option<PixelRect>,
        output: impl Write,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<(), String> {
        self.source.check(cancelled)?;
        Plan::new(self, picture, native)?.write(self, output, cancelled)
    }

    pub(crate) fn save(
        &self,
        picture: &Picture,
        native: Option<PixelRect>,
        out: &File,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<(), String> {
        self.source.check(cancelled)?;
        if let Reader::Picture { file, bitmap: None, .. } = &self.source.reader
            && picture.layers.is_empty()
            && picture.source_grid().is_none()
            && self.orientation() == Orientation::NoTransforms
        {
            let selection = native
                .or_else(|| project(picture.crop, picture.source.dimensions(), self.dimensions()))
                .ok_or(LIMIT)?;
            if !selection.fits_inside(self.source.raw.0, self.source.raw.1) {
                return Err(LIMIT.into());
            }
            vips::save(file, selection, out, cancelled)?;
        } else {
            self.write_png(picture, native, out, cancelled)?;
        }
        self.source.check(cancelled)
    }

    pub(crate) fn attachment(
        &self,
        picture: &Picture,
        native: Option<PixelRect>,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Arc<RgbaImage>, String> {
        if picture.layers.is_empty() && picture.source_grid().is_none() {
            let selection = native
                .or_else(|| project(picture.crop, picture.source.dimensions(), self.dimensions()))
                .ok_or(LIMIT)?;
            let whole = selection == super::full(self.dimensions());
            match &self.source.reader {
                Reader::Page { .. } if whole => return picture.render().map_err(|e| e.to_string()),
                Reader::Page { .. } => {}
                Reader::Picture { .. } if !whole => {}
                _ => {
                    let target = crowbar_ui::quote::dimensions(selection.width, selection.height);
                    return self.region(selection, target, cancelled).map(Arc::new);
                }
            }
        }
        self.source.check(cancelled)?;
        let plan = Plan::new(self, picture, native)?;
        let (width, height) = (plan.columns.length, plan.rows.length);
        let mut rows = crowbar_ui::quote::AttachmentRows::new(width, height)?;
        plan.render(self, cancelled, Instant::now() + Duration::from_secs(20), |_, band| {
            rows.push(&band)
        })?;
        rows.finish().map(Arc::new)
    }
}
