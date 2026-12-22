// SPDX-License-Identifier: MIT
use super::{
    convert::{Converter, Reading},
    cuda::{Cuda, Planes},
    device::{Buffer, Gpu},
    error::Error,
    nvenc::{Input, Output, Session},
};
use crate::bubble::Worn;
use crate::picture::Size;
use std::{collections::VecDeque, rc::Rc};

/// Frames left in the encoder between ticks. The oldest is then two ticks
/// old when it is asked for, and its video is ready.
const DEPTH: usize = 2;

/// A frame the encoder has been given, by its places.
struct Pending {
    input: usize,
    output: usize,
}

/// Pictures to H.264 on an NVIDIA card, with none of them in the CPU's
/// memory: High profile at a constant quality, a key frame every two seconds,
/// no B-frames, in Annex B.
pub(crate) struct NvidiaEncoder {
    pending: VecDeque<Pending>,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
    planes: Planes,
    converter: Converter,
    session: Rc<Session>,
    newest: Option<usize>,
    next_output: usize,
    index: u64,
    finished: Vec<u8>,
    given: Vec<u8>,
}

impl NvidiaEncoder {
    /// Opens an encoder for frames of an even `size` at `rate` a second.
    pub(crate) fn new(gpu: &Gpu, size: Size, rate: u32) -> Result<Self, Error> {
        let cuda = Cuda::on(&gpu.context)?;
        let session = Session::open(&cuda, size, rate)?;
        let converter = Converter::new(&gpu.context, size)?;
        let planes = Planes::new(&cuda, &gpu.context, converter.luma(), converter.chroma())?;
        Ok(Self {
            pending: VecDeque::with_capacity(DEPTH),
            inputs: (0..DEPTH + 2)
                .map(|_| Input::new(&session, &cuda))
                .collect::<Result<_, _>>()?,
            outputs: (0..=DEPTH).map(|_| Output::new(&session)).collect::<Result<_, _>>()?,
            planes,
            converter,
            session,
            newest: None,
            next_output: 0,
            index: 0,
            finished: Vec::new(),
            given: Vec::new(),
        })
    }

    /// Makes the picture in `buffer` the one of the frames from here on.
    pub(crate) fn draw(&mut self, buffer: &Buffer) -> Result<Reading, Error> {
        let free = self.free()?;
        let reading = self.converter.draw(&buffer.texture)?;
        self.take_in(free)?;
        Ok(reading)
    }

    /// Has the camera's bubble in the frames from here on, or none.
    pub(crate) fn wear(&mut self, bubble: Option<Worn>) {
        self.converter.wear(bubble);
    }

    /// An input that neither the encoder nor the next frame needs.
    fn free(&mut self) -> Result<usize, Error> {
        loop {
            let unused = (0..self.inputs.len())
                .find(|input| self.newest != Some(*input) && self.pending.iter().all(|frame| frame.input != *input));
            if let Some(input) = unused {
                return Ok(input);
            }
            self.collect()?;
        }
    }

    /// Makes what the converter holds the picture of the frames from here on.
    fn take_in(&mut self, free: usize) -> Result<(), Error> {
        let Some(input) = self.inputs.get_mut(free) else {
            return Err(Error::Failed("the encoder has no frames".to_owned()));
        };
        input.refill(|frame| self.planes.copy_to(frame))?;
        self.newest = Some(free);
        Ok(())
    }

    /// Encodes one frame of the last picture drawn, and gives the video that
    /// is ready, which may be none or that of several frames.
    pub(crate) fn tick(&mut self) -> Result<&[u8], Error> {
        if self.converter.dress()? {
            let free = self.free()?;
            self.take_in(free)?;
        }
        let Some(newest) = self.newest else {
            return Err(Error::Failed("no picture has been drawn".to_owned()));
        };
        let output = self.next_output;
        if let (Some(input), Some(room)) = (self.inputs.get(newest), self.outputs.get(output)) {
            self.session.encode(input, room, self.index)?;
            self.pending.push_back(Pending { input: newest, output });
            self.next_output = (output + 1) % self.outputs.len();
            self.index += 1;
        }
        while self.pending.len() > DEPTH {
            self.collect()?;
        }
        Ok(self.give())
    }

    /// Encodes one frame as [`Self::tick`] does, and waits for its video.
    pub(crate) fn tick_at_once(&mut self) -> Result<&[u8], Error> {
        let ready = self.tick()?.to_vec();
        while self.collect()? {}
        self.finished.splice(..0, ready);
        Ok(self.give())
    }

    /// Ends the video, and gives what was left of it.
    pub(crate) fn finish(&mut self) -> Result<&[u8], Error> {
        self.session.end()?;
        while self.collect()? {}
        Ok(self.give())
    }

    /// Takes the oldest frame's video from the encoder. False means it has
    /// none.
    fn collect(&mut self) -> Result<bool, Error> {
        let Some(frame) = self.pending.pop_front() else {
            return Ok(false);
        };
        if let Some(output) = self.outputs.get(frame.output) {
            output.read(&mut self.finished)?;
        }
        Ok(true)
    }

    fn give(&mut self) -> &[u8] {
        std::mem::swap(&mut self.finished, &mut self.given);
        self.finished.clear();
        &self.given
    }
}

impl Drop for NvidiaEncoder {
    fn drop(&mut self) {
        while matches!(self.collect(), Ok(true)) {}
    }
}
