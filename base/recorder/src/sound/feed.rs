// SPDX-License-Identifier: MIT
//! The pipe that carries the mixed sound to FFmpeg, beside the picture.

use super::track::{Frame, RATE};
use rustix::pipe::{PipeFlags, pipe_with};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::sync::{Mutex, PoisonError};

/// Silence written ahead of the clock. FFmpeg writes the head of a file only
/// once it has this much sound to encode.
pub(crate) const LEAD: usize = 4096;
/// Ten seconds of sound the encoder has not taken.
const MOST_WAITING: usize = 10 * RATE as usize * size_of::<Frame>();

/// Gives each encoder that is tried a pipe of its own.
#[derive(Default)]
pub(crate) struct Feed(Mutex<Option<Writer>>);

/// The end of the pipe FFmpeg reads, for it to open by name.
pub(crate) struct Plug(File);

impl Plug {
    pub(crate) fn name(&self) -> String {
        format!("file:/proc/{}/fd/{}", std::process::id(), self.0.as_raw_fd())
    }
}

/// The other end, and the sound that does not fit in the pipe yet.
pub(crate) struct Writer {
    pipe: File,
    waiting: VecDeque<u8>,
}

impl Writer {
    pub(super) fn write(&mut self, frames: &[Frame]) -> io::Result<()> {
        self.waiting
            .extend(frames.iter().flatten().flat_map(|sample| sample.to_le_bytes()));
        if self.waiting.len() > MOST_WAITING {
            return Err(io::Error::other("The encoder takes no sound."));
        }
        self.pump()
    }

    /// Pass on what fits. Call it also when there is nothing to add: FFmpeg may
    /// need what waits here before it takes another picture.
    pub(super) fn pump(&mut self) -> io::Result<()> {
        while !self.waiting.is_empty() {
            match self.pipe.write(self.waiting.as_slices().0) {
                Ok(count) => drop(self.waiting.drain(..count)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Pass on the rest, waiting for as long as the encoder is there.
    pub(super) fn finish(mut self) -> io::Result<()> {
        rustix::io::ioctl_fionbio(&self.pipe, false)?;
        self.pipe.write_all(self.waiting.make_contiguous())
    }
}

impl Feed {
    /// As [`Feed::plug`], through a pipe of this many bytes.
    #[cfg(test)]
    pub(super) fn plug_of(&self, bytes: usize) -> io::Result<Plug> {
        let plug = self.plug()?;
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(writer) = &mut *held {
            let mut left = LEAD * size_of::<Frame>();
            while left > 0 {
                writer.pump()?;
                let mut some = vec![0; left.min(4096)];
                left -= io::Read::read(&mut &plug.0, &mut some)?;
            }
            rustix::pipe::fcntl_setpipe_size(&writer.pipe, bytes)?;
        }
        drop(held);
        Ok(plug)
    }

    /// A new pipe with the lead on its way, in place of the one before.
    pub(crate) fn plug(&self) -> io::Result<Plug> {
        let (reading, writing) = pipe_with(PipeFlags::CLOEXEC)?;
        rustix::io::ioctl_fionbio(&writing, true)?;
        let mut writer = Writer {
            pipe: File::from(writing),
            waiting: VecDeque::new(),
        };
        writer.write(&[Frame::default(); LEAD])?;
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(writer);
        Ok(Plug(reading.into()))
    }

    /// Pass on what fits of the lead, while an encoder begins.
    pub(crate) fn pump(&self) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .map_or(Ok(()), Writer::pump)
    }

    /// The end to write to of the last pipe made.
    pub(crate) fn take(&self) -> Option<Writer> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn the_lead_gets_through_the_smallest_pipe() {
        let feed = Feed::default();
        let (reading, writing) = pipe_with(PipeFlags::CLOEXEC).unwrap();
        rustix::pipe::fcntl_setpipe_size(&writing, 4096).unwrap();
        rustix::io::ioctl_fionbio(&writing, true).unwrap();
        let mut writer = Writer {
            pipe: File::from(writing),
            waiting: VecDeque::new(),
        };
        writer.write(&[[0.5, 0.25]; LEAD]).unwrap();
        *feed.0.lock().unwrap() = Some(writer);
        let mut reading = File::from(reading);
        let mut heard: Vec<u8> = Vec::new();
        while heard.len() < LEAD * size_of::<Frame>() {
            let mut some = [0; 1000];
            let count = reading.read(&mut some).unwrap();
            heard.extend(&some[..count]);
            feed.pump().unwrap();
        }
        assert!(heard.as_chunks::<4>().0.iter().enumerate().all(|(index, sample)| {
            let expected: f32 = if index % 2 == 0 { 0.5 } else { 0.25 };
            *sample == expected.to_le_bytes()
        }));
    }
}
