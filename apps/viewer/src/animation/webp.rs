// SPDX-License-Identifier: MIT

mod patches;

use super::{Frame, Summary, buffer, decode_error, frame_delay, input::Input};
use image_webp::{LoopCount, WebPDecoder};
pub(super) use patches::Patches;
use std::io::BufReader;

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
        decoder.set_memory_limit(super::MAX_FRAME_BYTES);
        let repeats = match decoder.loop_count() {
            LoopCount::Times(plays) => Some(u32::from(plays.get()) - 1),
            LoopCount::Forever => None,
        };
        let mut summary = Summary::new(decoder.dimensions(), repeats);
        let mut headers = patches::Headers::new(input, summary.dimensions).map_err(decode_error)?;
        while let Some(patch) = headers.next().map_err(decode_error)? {
            summary.add(patch.delay)?;
        }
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
