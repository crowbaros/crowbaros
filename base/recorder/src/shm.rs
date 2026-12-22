// SPDX-License-Identifier: MIT
//! The route through ordinary memory: Fulcrum writes a picture into a shared
//! file, it is drawn once as NV12, and FFmpeg reads that for each frame.

use crate::encode::{BUFFERS, Memory, Offer, Route};
use crate::ffmpeg::{Encoding, encoders};
use crate::picture::{Size, draw};
use fulcrum_wire::protocol::wayland::wl_shm::format;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::time::Instant;

pub(crate) struct Shm {
    output: File,
    video: Option<Size>,
    picture: Size,
    buffers: Vec<File>,
    frame: Vec<u8>,
    encoding: Option<Encoding>,
}

impl Shm {
    /// A route that writes the recording to `output`.
    pub(crate) fn new(output: File) -> Self {
        Self {
            output,
            video: None,
            picture: Size { width: 0, height: 0 },
            buffers: Vec::new(),
            frame: Vec::new(),
            encoding: None,
        }
    }

    fn start(&mut self, video: Size) -> io::Result<Encoding> {
        for encoder in encoders(video) {
            match encoder.start(video, &self.output, &self.frame) {
                Ok(encoding) => {
                    eprintln!("Recording {}x{} with {}.", video.width, video.height, encoder.name());
                    return Ok(encoding);
                }
                Err(error) => eprintln!("{} did not start: {error}", encoder.name()),
            }
        }
        Err(io::Error::other("No video encoder could start."))
    }
}

impl Route for Shm {
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>> {
        let format = [format::XRGB8888, format::ARGB8888]
            .into_iter()
            .find(|format| offer.shm_formats.contains(format))
            .ok_or_else(|| io::Error::other("Fulcrum offers no pixel format the recorder reads."))?;
        let Size { width, height } = offer.size;
        let bytes = u64::from(width) * u64::from(height) * 4;
        if bytes == 0 || i32::try_from(bytes).is_err() {
            return Err(io::Error::other("Fulcrum offers a picture of an impossible size."));
        }
        let mut buffers = Vec::with_capacity(BUFFERS);
        let mut memory = Vec::with_capacity(BUFFERS);
        for _ in 0..BUFFERS {
            let fd = memfd_create("crowbar-recorder", MemfdFlags::CLOEXEC)?;
            ftruncate(&fd, bytes)?;
            buffers.push(File::from(fd.try_clone()?));
            memory.push(Memory::Shm {
                fd,
                format,
                stride: width * 4,
            });
        }
        self.buffers = buffers;
        self.picture = offer.size;
        let video = *self.video.get_or_insert_with(|| offer.size.of_video());
        self.frame.resize(video.frame_len(), 0);
        Ok(memory)
    }

    fn show(&mut self, buffer: usize) -> io::Result<()> {
        let (Some(video), Some(file)) = (self.video, self.buffers.get(buffer)) else {
            return Err(io::Error::other("There is no such buffer."));
        };
        let stride = u64::from(self.picture.width) * 4;
        let read = |row: u32, out: &mut [u8]| file.read_exact_at(out, u64::from(row) * stride);
        draw(&read, self.picture, video, &mut self.frame)
    }

    fn emit(&mut self, frames: u64) -> io::Result<()> {
        let mut left = frames;
        if self.encoding.is_none()
            && left > 0
            && let Some(video) = self.video
        {
            self.encoding = Some(self.start(video)?);
            left -= 1;
        }
        if let Some(encoding) = &mut self.encoding {
            for _ in 0..left {
                encoding.write(&self.frame)?;
            }
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>, by: Instant) -> io::Result<()> {
        self.encoding.take().map_or(Ok(()), |encoding| encoding.finish(by))
    }
}
