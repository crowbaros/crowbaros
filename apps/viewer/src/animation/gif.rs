// SPDX-License-Identifier: MIT

use super::{
    Frame, Input, Summary, buffer,
    canvas::{Canvas, View, coverage},
    decode_error, frame_delay,
};
use ::gif::{DecodeOptions, Decoder, DisposalMethod, MemoryLimit, Repeat};
use std::{num::NonZeroU64, time::Duration};

pub(super) struct Gif {
    frames: Decoder<Input>,
    canvas: Canvas,
}

fn reader(input: Input, metadata_only: bool) -> Result<Decoder<Input>, String> {
    let mut options = DecodeOptions::new();
    options.skip_frame_decoding(metadata_only);
    options.check_frame_consistency(true);
    options.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(2 << 20).unwrap_or(NonZeroU64::MIN)));
    options.read_info(input).map_err(decode_error)
}

fn delay(centiseconds: u16) -> Duration {
    frame_delay((u32::from(centiseconds) * 10, 1))
}

pub(super) struct Headers(Decoder<Input>);

impl Headers {
    pub(super) fn open(input: &Input) -> Result<(Summary, Self), String> {
        let frames = reader(input.clone(), true)?;
        let repeats = match frames.repeat() {
            Repeat::Finite(n) => Some(u32::from(n)),
            Repeat::Infinite => None,
        };
        let dimensions = (u32::from(frames.width()), u32::from(frames.height()));
        Ok((Summary::new(dimensions, repeats), Self(frames)))
    }

    pub(super) fn next_delay(&mut self) -> Result<Option<Duration>, String> {
        Ok(self
            .0
            .next_frame_info()
            .map_err(decode_error)?
            .map(|frame| delay(frame.delay)))
    }
}

impl Gif {
    pub(super) fn new(input: &Input, summary: &Summary, view: View) -> Result<Self, String> {
        let frames = reader(input.clone(), false)?;
        if (u32::from(frames.width()), u32::from(frames.height())) != summary.dimensions {
            return Err("The animation changed while reading it.".into());
        }
        Ok(Self {
            frames,
            canvas: Canvas::new(view)?,
        })
    }

    pub(super) fn read(&mut self, input: &Input, wanted: bool) -> Result<Frame, String> {
        let frame = self
            .frames
            .next_frame_info()
            .map_err(decode_error)?
            .ok_or("Missing GIF frame.")?;
        let delay = delay(frame.delay);
        let left = u32::from(frame.left);
        let top = u32::from(frame.top);
        let width = u32::from(frame.width);
        let height = u32::from(frame.height);
        let transparent = frame.transparent;
        let disposal = frame.dispose;
        let passes: &[(u32, usize)] = if frame.interlaced {
            &[(0, 8), (4, 8), (2, 4), (1, 2)]
        } else {
            &[(0, 1)]
        };
        if width == 0 || height == 0 {
            return Err("A GIF frame has no pixels.".into());
        }
        let mut palette = [[0; 4]; 256];
        for (index, color) in self
            .frames
            .palette()
            .map_err(decode_error)?
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
        {
            if Some(index as u8) != transparent {
                palette[index] = [color[0], color[1], color[2], 255];
            }
        }
        let canvas = &mut self.canvas;
        let columns = coverage(&canvas.x, left, width);
        let mut row = buffer(width as usize)?;
        let mut rgba = if wanted { canvas.rgba.clone() } else { Vec::new() };
        let visible = rgba.as_chunks_mut::<4>().0;
        let previous = canvas.rgba.as_chunks_mut::<4>().0;
        for y in passes.iter().flat_map(|&(start, step)| (start..height).step_by(step)) {
            input.check().map_err(decode_error)?;
            if !self.frames.fill_buffer(&mut row).map_err(decode_error)? {
                return Err("Incomplete GIF frame.".into());
            }
            for dy in coverage(&canvas.y, top + y, 1) {
                let start = dy * canvas.x.len();
                for dx in columns.clone() {
                    let index = start + dx;
                    let color = palette[usize::from(row[(canvas.x[dx] - left) as usize])];
                    if color[3] != 0 {
                        if wanted {
                            visible[index] = color;
                        }
                        if matches!(disposal, DisposalMethod::Keep | DisposalMethod::Any) {
                            previous[index] = color;
                        }
                    }
                    if disposal == DisposalMethod::Background {
                        previous[index] = [0; 4];
                    }
                }
            }
        }
        Ok(Frame { rgba, delay })
    }
}
