// SPDX-License-Identifier: MIT
//! The route through ordinary memory: Fulcrum writes a picture into a shared
//! file, it is drawn once as NV12, and FFmpeg reads that for each frame.

use crate::bubble::{Overlay, Worn, disc};
use crate::encode::{BUFFERS, Memory, Offer, Plan, Route};
use crate::ffmpeg::{self, Encoding};
use crate::pace::By;
use crate::picture::{Size, draw};
use crate::sound::Feed;
use fulcrum_wire::protocol::wayland::wl_shm::format;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

pub(crate) struct Shm {
    /// What is left to try once this one fails.
    plan: Option<Plan>,
    output: File,
    feed: Arc<Feed>,
    video: Option<Size>,
    picture: Size,
    /// The size of the picture shown last, which that of the buffers may not be.
    shown: Size,
    buffers: Vec<File>,
    frame: Vec<u8>,
    overlay: Overlay,
    /// The bubble to be in the frame, and whether it is drawn as it is.
    worn: Option<Worn>,
    dressed: bool,
    encoding: Option<Encoding>,
}

impl Shm {
    /// A route that writes the recording to `output`, with the sound of `feed`.
    pub(crate) fn new(plan: Plan, output: File, feed: Arc<Feed>) -> Self {
        Self {
            plan: Some(plan),
            output,
            feed,
            video: None,
            picture: Size { width: 0, height: 0 },
            shown: Size { width: 1, height: 1 },
            buffers: Vec::new(),
            frame: Vec::new(),
            overlay: Overlay::default(),
            worn: None,
            dressed: true,
            encoding: None,
        }
    }

    /// Draw the bubble as it is to be, unless it is drawn already.
    fn dress(&mut self) {
        let Some(video) = self.video.filter(|_| !std::mem::replace(&mut self.dressed, true)) else {
            return;
        };
        match &self.worn {
            Some(worn) => {
                let at = disc(worn.bubble, self.shown.placed_in(video));
                self.overlay.lay(&worn.face, at, video, &mut self.frame);
            }
            None => self.overlay.lift(video, &mut self.frame),
        }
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
        self.overlay.covered();
        draw(&read, self.picture, video, &mut self.frame)?;
        self.shown = self.picture;
        self.dressed = self.worn.is_none();
        Ok(())
    }

    fn wear(&mut self, bubble: Option<Worn>) {
        if Worn::differs(self.worn.as_ref(), bubble.as_ref()) {
            self.worn = bubble;
            self.dressed = false;
        }
    }

    fn next(&self) -> Option<Plan> {
        self.encoding.as_ref().and(self.plan.clone())
    }

    fn emit(&mut self, by: By<'_>) -> io::Result<()> {
        self.dress();
        if let Some(encoding) = &mut self.encoding {
            return encoding.write(&self.frame, by);
        }
        let (Some(video), Some(plan)) = (self.video, self.plan.take()) else {
            return Err(io::Error::other("There is no picture."));
        };
        let (encoding, after) = ffmpeg::start(video, &self.output, &self.frame, &self.feed, &plan.hardware, by)?;
        self.encoding = Some(encoding);
        self.plan = plan.past(after);
        Ok(())
    }

    fn finish(mut self: Box<Self>, by: By<'_>) -> io::Result<()> {
        self.encoding.take().map_or(Ok(()), |encoding| encoding.finish(by))
    }
}
