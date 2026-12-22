// SPDX-License-Identifier: MIT
//! The routes through the GPU: Fulcrum draws into its memory, and the picture
//! goes to NVENC there or is read back as NV12 for FFmpeg to encode.

use crate::bubble::Worn;
use crate::encode::{Attempt, BUFFERS, DmabufOffer, Memory, Offer, Plan, Route};
use crate::ffmpeg::{self, Encoding};
use crate::gpu::{self, Buffer, Gpu, NvidiaEncoder, PictureReader, Reading};
use crate::pace::{By, RATE};
use crate::picture::Size;
use crate::shm::Shm;
use crate::sound::Feed;
use std::fs::File;
use std::io;
use std::sync::Arc;

impl From<gpu::Error> for io::Error {
    fn from(error: gpu::Error) -> Self {
        Self::other(error)
    }
}

enum Way {
    Nvidia(Box<NvidiaEncoder>),
    Readback(Box<PictureReader>),
}

struct Graphics {
    /// What is left to try once this one fails.
    next: Option<Plan>,
    /// FFmpeg's encoders on a GPU, for pictures read back.
    plan: Plan,
    output: File,
    feed: Arc<Feed>,
    video: Size,
    way: Way,
    encoding: Option<Encoding>,
    /// Frames written.
    frames: u64,
    /// The GPU's reading of the buffer shown last.
    reading: Option<Reading>,
    buffers: Vec<Buffer>,
    gpu: Gpu,
}

impl Graphics {
    fn open(plan: Plan, offer: &DmabufOffer, picture: Size, output: File, feed: Arc<Feed>) -> io::Result<Self> {
        let gpu = Gpu::open_device(offer.device)?;
        let video = picture.of_video();
        let way = match plan.attempt {
            Attempt::Nvidia => Way::Nvidia(Box::new(NvidiaEncoder::new(&gpu, video, RATE)?)),
            Attempt::Readback => Way::Readback(Box::new(PictureReader::new(&gpu, video)?)),
            Attempt::Memory => return Err(io::Error::other("Ordinary memory is not the GPU's.")),
        };
        Ok(Self {
            next: plan.clone().next(),
            plan,
            output,
            feed,
            video,
            way,
            encoding: None,
            frames: 0,
            reading: None,
            buffers: Vec::new(),
            gpu,
        })
    }

    fn settle(&mut self) -> io::Result<()> {
        self.reading.take().map_or(Ok(()), Reading::wait)?;
        Ok(())
    }
}

impl Route for Graphics {
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>> {
        let dmabuf = offer
            .dmabuf
            .as_ref()
            .ok_or_else(|| io::Error::other("Fulcrum stopped offering memory of the GPU."))?;
        self.settle()?;
        self.buffers = (0..BUFFERS)
            .map(|_| self.gpu.allocate(offer.size, &dmabuf.formats))
            .collect::<Result<_, _>>()?;
        self.buffers
            .iter()
            .map(|buffer| {
                Ok(Memory::Dmabuf {
                    planes: buffer.planes()?,
                    format: buffer.fourcc(),
                    modifier: buffer.modifier(),
                })
            })
            .collect()
    }

    fn show(&mut self, buffer: usize) -> io::Result<()> {
        self.settle()?;
        let buffer = self
            .buffers
            .get(buffer)
            .ok_or_else(|| io::Error::other("There is no such buffer."))?;
        self.reading = Some(match &mut self.way {
            Way::Nvidia(encoder) => encoder.draw(buffer)?,
            Way::Readback(reader) => reader.draw(buffer)?,
        });
        Ok(())
    }

    fn next(&self) -> Option<Plan> {
        self.next.clone()
    }

    fn wear(&mut self, bubble: Option<Worn>) {
        match &mut self.way {
            Way::Nvidia(encoder) => encoder.wear(bubble),
            Way::Readback(reader) => reader.wear(bubble),
        }
    }

    fn emit(&mut self, by: By<'_>) -> io::Result<()> {
        match (&mut self.way, &mut self.encoding) {
            (Way::Nvidia(encoder), Some(encoding)) => encoding.write(encoder.tick()?, by)?,
            (Way::Readback(reader), Some(encoding)) => encoding.write(reader.tick()?, by)?,
            (Way::Nvidia(encoder), encoding) => {
                *encoding = Some(Encoding::wrap(&self.output, encoder.tick_at_once()?, &self.feed, by)?);
            }
            (Way::Readback(reader), encoding) => {
                let (started, after) = ffmpeg::start(
                    self.video,
                    &self.output,
                    reader.tick()?,
                    &self.feed,
                    &self.plan.hardware,
                    by,
                )?;
                *encoding = Some(started);
                self.next = self.plan.clone().past(after);
            }
        }
        self.frames += 1;
        Ok(())
    }

    fn finish(mut self: Box<Self>, by: By<'_>) -> io::Result<()> {
        let last = if matches!(self.way, Way::Nvidia(_)) && self.frames == 1 {
            self.emit(by)
        } else {
            Ok(())
        };
        let Some(mut encoding) = self.encoding.take() else {
            return last;
        };
        let rest = match &mut self.way {
            Way::Nvidia(encoder) => encoder
                .finish()
                .map_err(io::Error::from)
                .and_then(|video| encoding.write(video, by)),
            Way::Readback(_) => Ok(()),
        };
        let finished = encoding.finish(by);
        last.and(rest).and(finished)
    }
}

/// The first route of a [`Plan`] that takes Fulcrum's first offer: the GPU's
/// memory where Fulcrum offers it and the GPU can record, else ordinary memory.
pub(crate) struct Fitting {
    plan: Plan,
    output: File,
    feed: Arc<Feed>,
    chosen: Option<Box<dyn Route>>,
}

impl Fitting {
    /// A route that writes the recording to `output`, with the sound of `feed`.
    pub(crate) fn new(plan: Plan, output: File, feed: Arc<Feed>) -> Self {
        Self {
            plan,
            output,
            feed,
            chosen: None,
        }
    }

    fn chosen(&mut self) -> io::Result<&mut Box<dyn Route>> {
        self.chosen
            .as_mut()
            .ok_or_else(|| io::Error::other("There are no buffers yet."))
    }

    fn fitted(&self, plan: Plan, offer: &Offer) -> io::Result<(Box<dyn Route>, Vec<Memory>)> {
        let output = self.output.try_clone()?;
        let feed = Arc::clone(&self.feed);
        let mut route: Box<dyn Route> = match (plan.attempt, &offer.dmabuf) {
            (Attempt::Memory, _) => Box::new(Shm::new(plan, output, feed)),
            (_, Some(dmabuf)) => Box::new(Graphics::open(plan, dmabuf, offer.size, output, feed)?),
            (_, None) => return Err(io::Error::other("Fulcrum offers none of the GPU's memory.")),
        };
        let memory = route.allocate(offer)?;
        Ok((route, memory))
    }
}

fn described(attempt: Attempt) -> &'static str {
    match attempt {
        Attempt::Nvidia => "NVENC in the GPU's memory",
        Attempt::Readback => "pictures read back from the GPU",
        Attempt::Memory => "pictures in ordinary memory",
    }
}

impl Route for Fitting {
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>> {
        if let Some(route) = &mut self.chosen {
            return route.allocate(offer);
        }
        let mut plan = self.plan.clone();
        loop {
            let way = described(plan.attempt);
            match (self.fitted(plan.clone(), offer), plan.next()) {
                (Ok((route, memory)), _) => {
                    eprintln!("Recording with {way}.");
                    self.chosen = Some(route);
                    return Ok(memory);
                }
                (Err(error), None) => return Err(error),
                (Err(error), Some(next)) => {
                    eprintln!("Not recording with {way}: {error}");
                    plan = next;
                }
            }
        }
    }

    fn next(&self) -> Option<Plan> {
        self.chosen.as_ref()?.next()
    }

    fn show(&mut self, buffer: usize) -> io::Result<()> {
        self.chosen()?.show(buffer)
    }

    fn wear(&mut self, bubble: Option<Worn>) {
        if let Some(route) = &mut self.chosen {
            route.wear(bubble);
        }
    }

    fn emit(&mut self, by: By<'_>) -> io::Result<()> {
        self.chosen()?.emit(by)
    }

    fn finish(self: Box<Self>, by: By<'_>) -> io::Result<()> {
        self.chosen.map_or(Ok(()), |route| route.finish(by))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Part;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const PICTURE: Size = Size {
        width: 640,
        height: 360,
    };

    fn plan(attempt: Attempt) -> Plan {
        Plan {
            attempt,
            hardware: ffmpeg::hardware(std::path::Path::new("/dev")),
        }
    }

    /// What `ffprobe` says of the video, one value to a line.
    fn probed(file: &std::path::Path, entries: &str) -> Vec<String> {
        let answer = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v",
                "-count_frames",
                "-show_entries",
                entries,
                "-of",
                "default=nw=1:nk=1",
            ])
            .arg(file)
            .output()
            .unwrap();
        assert!(answer.status.success());
        String::from_utf8(answer.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn offer(gpu: &Gpu, device: u64, size: Size) -> Offer {
        Offer {
            size,
            shm_formats: Vec::new(),
            dmabuf: Some(DmabufOffer {
                device,
                formats: gpu.formats(),
            }),
        }
    }

    #[test]
    fn each_way_through_the_gpu_makes_a_video_of_the_frames_it_was_asked_for() {
        let Some((gpu, device)) = gpu::tests::gpu_and_device() else {
            return;
        };
        if !crate::tests::tools::installed(&["ffmpeg", "ffprobe"]) {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let by = Instant::now() + Duration::from_secs(60);
        for attempt in [Attempt::Nvidia, Attempt::Readback] {
            let path = folder.path().join(format!("{attempt:?}.mp4"));
            let output = File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let first = offer(&gpu, device, PICTURE);
            let feed = Arc::new(Feed::default());
            let mut route = match Graphics::open(
                plan(attempt),
                first.dmabuf.as_ref().unwrap(),
                PICTURE,
                output,
                Arc::clone(&feed),
            ) {
                Ok(route) => route,
                Err(error) => {
                    gpu::tests::skipped(error);
                    continue;
                }
            };
            let smaller = Size {
                width: 200,
                height: 300,
            };
            for (size, frames) in [(PICTURE, 45), (smaller, 46)] {
                assert_eq!(route.allocate(&offer(&gpu, device, size)).unwrap().len(), BUFFERS);
                let whole = Part {
                    x: 0,
                    y: 0,
                    width: size.width,
                    height: size.height,
                };
                for buffer in 0..BUFFERS {
                    route.buffers[buffer].paint(&[(whole, [1., 0.5, 0.])]).unwrap();
                    route.show(buffer).unwrap();
                }
                for _ in 0..frames {
                    route.emit(&|| by).unwrap();
                    drop(feed.take());
                    assert!(path.metadata().unwrap().len() > 0, "{attempt:?}");
                }
            }
            Box::new(route).finish(&|| by).unwrap();
            let video = probed(
                &path,
                "stream=profile,width,height,color_range,color_space,color_transfer,color_primaries,r_frame_rate,nb_read_frames",
            );
            for value in ["High", "640", "360", "tv", "bt709", "60/1", "91"] {
                assert!(
                    video.iter().any(|line| line == value),
                    "{attempt:?}: {value} is not in {video:?}"
                );
            }
            let times = probed(&path, "frame=pts_time");
            for (frame, time) in (0u32..).zip(&times) {
                let due = f64::from(frame) / f64::from(RATE);
                assert!(
                    (time.parse::<f64>().unwrap() - due).abs() < 0.001,
                    "{attempt:?}: frame {frame} is at {time}"
                );
            }
        }
    }

    #[test]
    fn a_device_that_is_not_there_leaves_ordinary_memory() {
        let mut route = Fitting::new(plan(Attempt::Nvidia), tempfile::tempfile().unwrap(), Arc::default());
        let offer = Offer {
            size: PICTURE,
            shm_formats: vec![fulcrum_wire::protocol::wayland::wl_shm::format::XRGB8888],
            dmabuf: Some(DmabufOffer {
                device: 0,
                formats: Vec::new(),
            }),
        };
        let memory = route.allocate(&offer).unwrap();
        assert!(memory.iter().all(|memory| matches!(memory, Memory::Shm { .. })));
    }
}
