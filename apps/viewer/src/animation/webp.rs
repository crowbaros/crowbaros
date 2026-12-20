// SPDX-License-Identifier: MIT

use super::{Frame, MAX_FRAME_BYTES, Summary, buffer, decode_error, frame_delay, input::Input};
use image_webp::{LoopCount, WebPDecoder};
use std::io::{self, BufReader, Read};

type Decoder = WebPDecoder<BufReader<Input>>;

pub(super) struct WebP {
    decoder: Decoder,
}

impl WebP {
    pub(super) fn open(input: &Input) -> Result<Option<(Self, Summary)>, String> {
        let mut decoder = Decoder::new(BufReader::new(input.clone())).map_err(decode_error)?;
        if !decoder.is_animated() {
            return Ok(None);
        }
        decoder.set_memory_limit(MAX_FRAME_BYTES);
        let repeats = match decoder.loop_count() {
            LoopCount::Times(plays) => Some(u32::from(plays.get()) - 1),
            LoopCount::Forever => None,
        };
        let mut summary = Summary::new(decoder.dimensions(), repeats);
        inspect(input, &mut summary).map_err(decode_error)?;
        if u32::try_from(summary.count) != Ok(decoder.num_frames()) {
            return Err("Invalid WebP frame count.".into());
        }
        Ok(Some((Self { decoder }, summary)))
    }

    pub(super) fn rewind(&mut self) {
        self.decoder.reset_animation();
    }

    pub(super) fn read(&mut self, wanted: bool, bytes: usize) -> Result<Frame, String> {
        let alpha = self.decoder.has_alpha();
        let size = if alpha { bytes } else { bytes / 4 * 3 };
        if self.decoder.output_buffer_size() != Some(size) {
            return Err("Invalid WebP frame dimensions.".into());
        }
        let mut rgba = buffer(if wanted { bytes } else { size })?;
        let ms = self.decoder.read_frame(&mut rgba[..size]).map_err(decode_error)?;
        if wanted && !alpha {
            for pixel in (0..bytes / 4).rev() {
                rgba.copy_within(pixel * 3..pixel * 3 + 3, pixel * 4);
                rgba[pixel * 4 + 3] = 255;
            }
        }
        Ok(Frame {
            rgba,
            delay: frame_delay((ms, 1)),
        })
    }
}

fn inspect(input: &Input, summary: &mut Summary) -> io::Result<()> {
    let mut reader = BufReader::new(input.clone());
    let mut header = [0; 12];
    reader.read_exact(&mut header)?;
    let end = 8 + u64::from(le32(&header[4..8]));
    if end > input.size() {
        return Err(io::Error::other("Incomplete WebP file."));
    }
    let mut position = 12u64;
    while position < end {
        let mut chunk = [0; 8];
        reader.read_exact(&mut chunk)?;
        let len = u64::from(le32(&chunk[4..]));
        let padded = len + (len & 1);
        position = position
            .checked_add(8 + padded)
            .filter(|pos| *pos <= end)
            .ok_or_else(|| io::Error::other("Invalid WebP chunk size."))?;
        let mut consumed = 0;
        if &chunk[..4] == b"ANMF" {
            if len < 32 || len > MAX_FRAME_BYTES as u64 {
                return Err(io::Error::other(
                    "The encoded WebP frame exceeds the frame memory limit or is incomplete.",
                ));
            }
            let mut frame = [0; 16];
            reader.read_exact(&mut frame)?;
            summary
                .add(frame_delay((le24(&frame[12..]), 1)))
                .map_err(io::Error::other)?;
            let size = (le24(&frame[6..]) + 1, le24(&frame[9..]) + 1);
            if le24(&frame[..]) * 2 + size.0 > summary.dimensions.0
                || le24(&frame[3..]) * 2 + size.1 > summary.dimensions.1
            {
                return Err(io::Error::other("WebP frame outside the canvas."));
            }
            consumed = 16 + check_bitstream(&mut reader, len - 16, size)?;
        }
        reader.seek_relative((padded - consumed) as i64)?;
    }
    Ok(())
}

fn check_bitstream(reader: &mut BufReader<Input>, bytes: u64, dimensions: (u32, u32)) -> io::Result<u64> {
    let mut consumed = 0;
    loop {
        let mut subchunk = [0; 8];
        reader.read_exact(&mut subchunk)?;
        let len = u64::from(le32(&subchunk[4..]));
        consumed += 8;
        if consumed + len + (len & 1) > bytes {
            return Err(io::Error::other("Invalid WebP frame size."));
        }
        match &subchunk[..4] {
            b"ALPH" if consumed == 8 => {
                let skip = len + (len & 1);
                reader.seek_relative(skip as i64)?;
                consumed += skip;
            }
            b"VP8L" if consumed == 8 => return Ok(consumed),
            b"VP8 " if len >= 10 => {
                let mut header = [0; 10];
                reader.read_exact(&mut header)?;
                let dimension = |a, b| u32::from(u16::from_le_bytes([a, b]) & 0x3fff);
                if (dimension(header[6], header[7]), dimension(header[8], header[9])) != dimensions {
                    return Err(io::Error::other("A WebP frame does not match its dimensions."));
                }
                return Ok(consumed + 10);
            }
            _ => return Err(io::Error::other("Invalid WebP frame data.")),
        }
    }
}

fn le24(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], 0])
}

fn le32(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], data[3]])
}
