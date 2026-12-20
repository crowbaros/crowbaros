// SPDX-License-Identifier: MIT

use super::{Frame, Summary, buffer, decode_error, frame_delay, input::Input};
use ::gif::{ColorOutput, DecodeOptions, Decoder, DisposalMethod, MemoryLimit, Repeat};
use std::{num::NonZeroU64, time::Duration};

pub(super) struct Gif {
    frames: Decoder<Input>,
    canvas: Vec<u8>,
}

fn reader(input: Input, metadata_only: bool) -> Result<Decoder<Input>, String> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.skip_frame_decoding(metadata_only);
    options.check_frame_consistency(true);
    options.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(2 << 20).unwrap_or(NonZeroU64::MIN)));
    options.read_info(input).map_err(decode_error)
}

fn delay(centiseconds: u16) -> Duration {
    frame_delay((u32::from(centiseconds) * 10, 1))
}

pub(super) fn inspect(input: &Input) -> Result<Summary, String> {
    let mut frames = reader(input.clone(), true)?;
    let repeats = match frames.repeat() {
        Repeat::Finite(n) => Some(u32::from(n)),
        Repeat::Infinite => None,
    };
    let mut summary = Summary::new((u32::from(frames.width()), u32::from(frames.height())), repeats);
    while let Some(frame) = frames.next_frame_info().map_err(decode_error)? {
        summary.add(delay(frame.delay))?;
    }
    Ok(summary)
}

impl Gif {
    pub(super) fn new(input: &Input, summary: &Summary, bytes: usize) -> Result<Self, String> {
        let frames = reader(input.clone(), false)?;
        if (u32::from(frames.width()), u32::from(frames.height())) != summary.dimensions {
            return Err("The animation changed while reading it.".into());
        }
        Ok(Self {
            frames,
            canvas: buffer(bytes)?,
        })
    }

    pub(super) fn read(&mut self, wanted: bool) -> Result<Frame, String> {
        let stride = usize::from(self.frames.width()) * 4;
        let frame = self
            .frames
            .next_frame_info()
            .map_err(decode_error)?
            .ok_or("Missing GIF frame.")?;
        let delay = delay(frame.delay);
        let left = usize::from(frame.left) * 4;
        let top = usize::from(frame.top);
        let row_bytes = usize::from(frame.width) * 4;
        let disposal = frame.dispose;
        if row_bytes == 0 || frame.height == 0 {
            return Err("A GIF frame has no pixels.".into());
        }
        let mut patch = buffer(self.frames.buffer_size())?;
        self.frames.read_into_buffer(&mut patch).map_err(decode_error)?;
        let mut rgba = if wanted { self.canvas.clone() } else { Vec::new() };
        for (y, row) in patch.chunks_exact(row_bytes).enumerate() {
            let start = (top + y) * stride + left;
            let range = start..start + row_bytes;
            let previous = &mut self.canvas[range.clone()];
            if wanted {
                overlay(&mut rgba[range], row);
            }
            match disposal {
                DisposalMethod::Any | DisposalMethod::Keep => overlay(previous, row),
                DisposalMethod::Background => previous.fill(0),
                DisposalMethod::Previous => (),
            }
        }
        Ok(Frame { rgba, delay })
    }
}

fn overlay(destination: &mut [u8], patch: &[u8]) {
    for (pixel, color) in destination
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(patch.as_chunks::<4>().0)
    {
        if color[3] != 0 {
            *pixel = *color;
        }
    }
}
