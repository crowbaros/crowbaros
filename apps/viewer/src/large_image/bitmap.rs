// SPDX-License-Identifier: MIT
use crowbar_markup::PixelRect;
use image::{Rgba, RgbaImage};
use std::{
    fs::File,
    os::unix::fs::FileExt,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct Bitmap {
    pub(super) dimensions: (u32, u32),
    offset: u64,
    stride: u64,
    top_down: bool,
    bits: u16,
    palette: Vec<[u8; 4]>,
}

impl Bitmap {
    pub(super) fn open(file: &File, size: u64) -> Result<Self, String> {
        let mut header = [0; 54];
        file.read_exact_at(&mut header, 0).map_err(|e| e.to_string())?;
        let word = |i: usize| u16::from_le_bytes([header[i], header[i + 1]]);
        let number = |i: usize| u32::from(word(i)) | (u32::from(word(i + 2)) << 16);
        let offset = u64::from(number(10));
        let dib = u64::from(number(14));
        let width = number(18) as i32;
        let height = number(22) as i32;
        let bits = word(28);
        if &header[0..2] != b"BM" || dib < 40 || offset < 14 + dib || width <= 0 || height == 0 || word(26) != 1 {
            return Err("Invalid bitmap header.".into());
        }
        if number(30) != 0 || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
            return Err("Cannot read a region of this compressed or extended bitmap safely.".into());
        }
        let dimensions = (width as u32, height.unsigned_abs());
        let stride = (u64::from(dimensions.0) * u64::from(bits)).div_ceil(32) * 4;
        if size.saturating_sub(offset) / stride < u64::from(dimensions.1) {
            return Err("Incomplete bitmap rows.".into());
        }
        let mut palette = Vec::new();
        if bits <= 8 {
            let count = match number(46) {
                0 => 1 << bits,
                count => count,
            };
            if count > 1 << bits || 14 + dib + 4 * u64::from(count) > offset {
                return Err("Invalid bitmap palette.".into());
            }
            let mut colors = vec![0; 4 * count as usize];
            file.read_exact_at(&mut colors, 14 + dib).map_err(|e| e.to_string())?;
            palette.extend(colors.as_chunks::<4>().0.iter().map(|&[b, g, r, _]| [r, g, b, 255]));
        }
        Ok(Self {
            dimensions,
            offset,
            stride,
            top_down: height < 0,
            bits,
            palette,
        })
    }

    fn color(&self, bytes: &[u8], bit: u64) -> Result<[u8; 4], String> {
        Ok(match self.bits {
            24 | 32 => [bytes[2], bytes[1], bytes[0], 255],
            16 => {
                let color = u16::from_le_bytes([bytes[0], bytes[1]]);
                let channel = |shift: u8| ((((color >> shift) & 31) * 255 + 15) / 31) as u8;
                [channel(10), channel(5), channel(0), 255]
            }
            _ => {
                let shift = 8 - self.bits - (bit % 8) as u16;
                let index = (u16::from(bytes[0]) >> shift) & ((1 << self.bits) - 1);
                *self.palette.get(usize::from(index)).ok_or("Missing bitmap color.")?
            }
        })
    }

    pub(super) fn region(
        &self,
        file: &File,
        rect: PixelRect,
        output: (u32, u32),
        cancelled: &AtomicBool,
    ) -> Result<RgbaImage, String> {
        crate::vips::validate(self.dimensions, rect, output)?;
        let end = Instant::now() + Duration::from_secs(20);
        let sample = |i, span, count| ((2 * u64::from(i) + 1) * u64::from(span) / (2 * u64::from(count))) as u32;
        let mut data = vec![0; 64 << 10];
        let mut image = RgbaImage::new(output.0, output.1);
        let last = (u64::from(rect.x + rect.width) * u64::from(self.bits)).div_ceil(8);
        let pixel_bytes = u64::from(self.bits).div_ceil(8);
        for (y, row) in image.rows_mut().enumerate() {
            let y = rect.y + sample(y as u32, rect.height, output.1);
            let physical = if self.top_down { y } else { self.dimensions.1 - 1 - y };
            let base = self.offset + u64::from(physical) * self.stride;
            let mut start = 0;
            let mut stop = 0;
            for (x, pixel) in row.enumerate() {
                let x = rect.x + sample(x as u32, rect.width, output.0);
                let bit = u64::from(x) * u64::from(self.bits);
                let byte = bit / 8;
                if byte + pixel_bytes > stop {
                    if cancelled.load(Ordering::Acquire) || Instant::now() >= end {
                        return Err("Reading the bitmap was stopped or took too long.".into());
                    }
                    start = byte;
                    stop = (start + data.len() as u64).min(last);
                    file.read_exact_at(&mut data[..(stop - start) as usize], base + start)
                        .map_err(|e| e.to_string())?;
                }
                *pixel = Rgba(self.color(&data[(byte - start) as usize..], bit)?);
            }
        }
        Ok(image)
    }
}
