// SPDX-License-Identifier: MIT

use super::super::{
    Frame, MAX_FRAME_BYTES,
    canvas::{Canvas, View, coverage},
    decode_error, frame_delay,
    input::Input,
};
use crowbar_markup::PixelRect;
use image::{ImageDecoder, RgbaImage};
use std::{
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write},
    time::Duration,
};

const IN_MEMORY_BYTES: u64 = 8 << 20;

pub(super) struct Patch {
    pub(super) delay: Duration,
    rect: PixelRect,
    offset: u64,
    bytes: u64,
    alpha_chunk: bool,
    blend: bool,
    dispose: bool,
}

pub(super) struct Headers {
    reader: BufReader<Input>,
    dimensions: (u32, u32),
    position: u64,
    end: u64,
    alpha: bool,
}

impl Headers {
    pub(super) fn new(input: &Input, dimensions: (u32, u32)) -> io::Result<Self> {
        let mut reader = BufReader::new(input.clone());
        let mut header = [0; 12];
        reader.read_exact(&mut header)?;
        let end = 8 + u64::from(le32(&header[4..]));
        if end > input.size() {
            return Err(io::Error::other("Incomplete WebP file."));
        }
        Ok(Self {
            reader,
            dimensions,
            position: 12,
            end,
            alpha: false,
        })
    }

    pub(super) fn next(&mut self) -> io::Result<Option<Patch>> {
        while self.position < self.end {
            let mut chunk = [0; 8];
            self.reader.read_exact(&mut chunk)?;
            let len = u64::from(le32(&chunk[4..]));
            let padded = len + (len & 1);
            let start = self.position + 8;
            self.position = start
                .checked_add(padded)
                .filter(|pos| *pos <= self.end)
                .ok_or_else(|| io::Error::other("Invalid WebP chunk size."))?;
            if &chunk[..4] == b"VP8X" && len >= 10 {
                let mut flags = [0];
                self.reader.read_exact(&mut flags)?;
                self.alpha = flags[0] & 0x10 != 0;
                self.reader.seek_relative(padded as i64 - 1)?;
                continue;
            }
            if &chunk[..4] != b"ANMF" {
                self.reader.seek_relative(padded as i64)?;
                continue;
            }
            if len < 32 || len > MAX_FRAME_BYTES as u64 {
                return Err(io::Error::other(
                    "The encoded WebP frame is incomplete or too large to decode safely.",
                ));
            }
            let mut frame = [0; 16];
            self.reader.read_exact(&mut frame)?;
            let rect = PixelRect {
                x: le24(&frame[..]) * 2,
                y: le24(&frame[3..]) * 2,
                width: le24(&frame[6..]) + 1,
                height: le24(&frame[9..]) + 1,
            };
            if !rect.fits_inside(self.dimensions.0, self.dimensions.1) || rect.width.max(rect.height) > 16_384 {
                return Err(io::Error::other("Invalid WebP frame dimensions."));
            }
            let (consumed, bytes, alpha_chunk) = self.bitstream(len - 16, rect)?;
            self.reader.seek_relative((padded - 16 - consumed) as i64)?;
            return Ok(Some(Patch {
                delay: frame_delay((le24(&frame[12..]), 1)),
                rect,
                offset: start + 16,
                bytes,
                alpha_chunk,
                blend: frame[15] & 2 == 0,
                dispose: frame[15] & 1 != 0,
            }));
        }
        Ok(None)
    }

    fn bitstream(&mut self, bytes: u64, rect: PixelRect) -> io::Result<(u64, u64, bool)> {
        let mut consumed = 0;
        loop {
            let mut subchunk = [0; 8];
            self.reader.read_exact(&mut subchunk)?;
            let len = u64::from(le32(&subchunk[4..]));
            consumed += 8;
            let end = consumed + len + (len & 1);
            if end > bytes {
                return Err(io::Error::other("Invalid WebP frame size."));
            }
            match &subchunk[..4] {
                b"ALPH" if consumed == 8 => {
                    self.reader.seek_relative((end - consumed) as i64)?;
                    consumed = end;
                }
                b"VP8L" if consumed == 8 => return Ok((consumed, end, false)),
                b"VP8 " if len >= 10 => {
                    let mut header = [0; 10];
                    self.reader.read_exact(&mut header)?;
                    let dimension = |a, b| u32::from(u16::from_le_bytes([a, b]) & 0x3fff);
                    if dimension(header[6], header[7]) != rect.width || dimension(header[8], header[9]) != rect.height {
                        return Err(io::Error::other("A WebP frame does not match its dimensions."));
                    }
                    return Ok((consumed + 10, end, consumed != 8));
                }
                _ => return Err(io::Error::other("Invalid WebP frame data.")),
            }
        }
    }
}

pub(in crate::animation) struct Patches {
    headers: Headers,
    canvas: Canvas,
}

impl Patches {
    pub(in crate::animation) fn new(input: &Input, dimensions: (u32, u32), view: View) -> Result<Self, String> {
        Ok(Self {
            headers: Headers::new(input, dimensions).map_err(decode_error)?,
            canvas: Canvas::new(view)?,
        })
    }

    pub(in crate::animation) fn read(&mut self, input: &Input, wanted: bool) -> Result<Frame, String> {
        let patch = self
            .headers
            .next()
            .map_err(decode_error)?
            .ok_or("Missing WebP frame.")?;
        let canvas = &mut self.canvas;
        let columns = coverage(&canvas.x, patch.rect.x, patch.rect.width);
        let rows = coverage(&canvas.y, patch.rect.y, patch.rect.height);
        let mut rgba = if wanted { canvas.rgba.clone() } else { Vec::new() };
        if !columns.is_empty() && !rows.is_empty() {
            let output = (columns.len() as u32, rows.len() as u32);
            let (pixels, sampled) = patch.pixels(input, canvas.view.rect, output)?;
            let previous = canvas.rgba.as_chunks_mut::<4>().0;
            let visible = rgba.as_chunks_mut::<4>().0;
            for y in rows.clone() {
                input.check().map_err(decode_error)?;
                for x in columns.clone() {
                    let at = if sampled {
                        ((x - columns.start) as u32, (y - rows.start) as u32)
                    } else {
                        (canvas.x[x] - patch.rect.x, canvas.y[y] - patch.rect.y)
                    };
                    let index = y * canvas.x.len() + x;
                    let color = pixels[at].0;
                    let color = if patch.blend {
                        blend(color, previous[index])
                    } else {
                        color
                    };
                    if wanted {
                        visible[index] = color;
                    }
                    previous[index] = if patch.dispose { [0; 4] } else { color };
                }
            }
        }
        if !self.headers.alpha {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        Ok(Frame {
            rgba,
            delay: patch.delay,
        })
    }
}

fn blend(source: [u8; 4], backdrop: [u8; 4]) -> [u8; 4] {
    let alpha = u32::from(source[3]);
    match alpha {
        0 => return backdrop,
        255 => return source,
        _ => (),
    }
    let remaining = (u32::from(backdrop[3]) * (255 - alpha) + 127) / 255;
    let total = alpha + remaining;
    let channel = |i: usize| {
        let weighted = u32::from(source[i]) * alpha + u32::from(backdrop[i]) * remaining;
        (weighted / total) as u8
    };
    [channel(0), channel(1), channel(2), total as u8]
}

impl Patch {
    fn header(&self) -> Vec<u8> {
        let mut header = b"RIFF\0\0\0\0WEBP".to_vec();
        if self.alpha_chunk {
            header.extend_from_slice(b"VP8X\x0a\0\0\0\x10\0\0\0");
            header.extend_from_slice(&(self.rect.width - 1).to_le_bytes()[..3]);
            header.extend_from_slice(&(self.rect.height - 1).to_le_bytes()[..3]);
        }
        let size = self.bytes as u32 + header.len() as u32 - 8;
        header[4..8].copy_from_slice(&size.to_le_bytes());
        header
    }

    fn pixels(&self, input: &Input, visible: PixelRect, output: (u32, u32)) -> Result<(RgbaImage, bool), String> {
        let mut source = input.clone();
        source.seek(SeekFrom::Start(self.offset)).map_err(decode_error)?;
        let mut frame = source.take(self.bytes);
        let mut header = self.header();
        let rect = self.rect;
        let dimensions = (rect.width, rect.height);
        if self.bytes <= IN_MEMORY_BYTES && u64::from(rect.width) * u64::from(rect.height) <= crate::vips::REGION_PIXELS
        {
            let start = header.len();
            header.try_reserve_exact(self.bytes as usize).map_err(decode_error)?;
            header.resize(start + self.bytes as usize, 0);
            frame.read_exact(&mut header[start..]).map_err(decode_error)?;
            let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(header)).map_err(decode_error)?;
            if decoder.dimensions() != dimensions {
                return Err("A WebP frame does not match its dimensions.".into());
            }
            let pixels = image::DynamicImage::from_decoder(decoder)
                .map_err(decode_error)?
                .into_rgba8();
            return Ok((pixels, false));
        }
        let mut file = tempfile::tempfile().map_err(decode_error)?;
        file.write_all(&header).map_err(decode_error)?;
        if io::copy(&mut frame, &mut file).map_err(decode_error)? != self.bytes {
            return Err("Incomplete WebP frame.".into());
        }
        file.rewind().map_err(decode_error)?;
        let left = rect.x.max(visible.x);
        let top = rect.y.max(visible.y);
        let crop = PixelRect {
            x: left - rect.x,
            y: top - rect.y,
            width: (rect.x + rect.width).min(visible.x + visible.width) - left,
            height: (rect.y + rect.height).min(visible.y + visible.height) - top,
        };
        let cancelled = input.cancellation().map_err(decode_error)?;
        let pixels = crate::vips::read_region(&file, dimensions, crop, output, &cancelled)?;
        Ok((pixels, true))
    }
}

fn le24(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], 0])
}

fn le32(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], data[3]])
}
