// SPDX-License-Identifier: MIT
//! The routes through the GPU: Fulcrum draws into its memory, and the picture
//! goes to NVENC there or is read back as NV12 for FFmpeg to encode.

use crate::encode::{BUFFERS, DmabufOffer, Memory, Offer, Route};
use crate::ffmpeg::{self, Encoding};
use crate::gpu::{self, Buffer, Gpu, NvidiaEncoder, PictureReader, Reading};
use crate::pace::RATE;
use crate::picture::Size;
use crate::shm::Shm;
use std::fs::File;
use std::io;
use std::time::Instant;

impl From<gpu::Error> for io::Error {
    fn from(error: gpu::Error) -> Self {
        Self::other(error)
    }
}

enum Way {
    Nvidia(Box<NvidiaEncoder>, Encoding),
    Readback(Box<PictureReader>, Option<Encoding>),
}

struct Graphics {
    output: File,
    video: Size,
    way: Way,
    /// The GPU's reading of the buffer shown last.
    reading: Option<Reading>,
    buffers: Vec<Buffer>,
    gpu: Gpu,
}

impl Graphics {
    fn open(offer: &DmabufOffer, picture: Size, output: File) -> io::Result<Self> {
        let gpu = Gpu::open_device(offer.device)?;
        let video = picture.of_video();
        let way = match NvidiaEncoder::new(&gpu, video, RATE) {
            Ok(encoder) => Way::Nvidia(Box::new(encoder), Encoding::wrap(&output)?),
            Err(error) => {
                eprintln!("NVENC did not start: {error}");
                Way::Readback(Box::new(PictureReader::new(&gpu, video)?), None)
            }
        };
        Ok(Self {
            output,
            video,
            way,
            reading: None,
            buffers: Vec::new(),
            gpu,
        })
    }

    fn name(&self) -> &'static str {
        match self.way {
            Way::Nvidia(..) => "NVENC in the GPU's memory",
            Way::Readback(..) => "pictures read back from the GPU",
        }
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
            Way::Nvidia(encoder, _) => encoder.draw(buffer)?,
            Way::Readback(reader, _) => reader.draw(buffer)?,
        });
        Ok(())
    }

    fn emit(&mut self, frames: u64) -> io::Result<()> {
        for _ in 0..frames {
            match &mut self.way {
                Way::Nvidia(encoder, encoding) => encoding.write(encoder.tick()?)?,
                Way::Readback(reader, Some(encoding)) => encoding.write(reader.tick()?)?,
                Way::Readback(reader, encoding) => {
                    *encoding = Some(ffmpeg::start(self.video, &self.output, reader.tick()?)?);
                }
            }
        }
        Ok(())
    }

    fn finish(self: Box<Self>, by: Instant) -> io::Result<()> {
        match self.way {
            Way::Nvidia(mut encoder, mut encoding) => {
                encoding.write(encoder.finish()?)?;
                encoding.finish(by)
            }
            Way::Readback(_, encoding) => encoding.map_or(Ok(()), |encoding| encoding.finish(by)),
        }
    }
}

/// The first route that takes Fulcrum's first offer: the GPU's memory where
/// Fulcrum offers it and the GPU can record, else ordinary memory.
pub(crate) struct Fitting {
    output: File,
    chosen: Option<Box<dyn Route>>,
}

impl Fitting {
    /// A route that writes the recording to `output`.
    pub(crate) fn new(output: File) -> Self {
        Self { output, chosen: None }
    }

    fn chosen(&mut self) -> io::Result<&mut Box<dyn Route>> {
        self.chosen
            .as_mut()
            .ok_or_else(|| io::Error::other("There are no buffers yet."))
    }

    fn graphics(&self, dmabuf: &DmabufOffer, offer: &Offer) -> io::Result<(Graphics, Vec<Memory>)> {
        let mut graphics = Graphics::open(dmabuf, offer.size, self.output.try_clone()?)?;
        let memory = graphics.allocate(offer)?;
        Ok((graphics, memory))
    }
}

impl Route for Fitting {
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>> {
        if let Some(route) = &mut self.chosen {
            return route.allocate(offer);
        }
        if let Some(dmabuf) = &offer.dmabuf {
            match self.graphics(dmabuf, offer) {
                Ok((graphics, memory)) => {
                    eprintln!("Recording with {}.", graphics.name());
                    self.chosen = Some(Box::new(graphics));
                    return Ok(memory);
                }
                Err(error) => eprintln!("The GPU's memory is not used: {error}"),
            }
        }
        let shm = Shm::new(self.output.try_clone()?);
        self.chosen.insert(Box::new(shm)).allocate(offer)
    }

    fn show(&mut self, buffer: usize) -> io::Result<()> {
        self.chosen()?.show(buffer)
    }

    fn emit(&mut self, frames: u64) -> io::Result<()> {
        self.chosen()?.emit(frames)
    }

    fn finish(self: Box<Self>, by: Instant) -> io::Result<()> {
        self.chosen.map_or(Ok(()), |route| route.finish(by))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Part;
    use std::process::Command;
    use std::time::Duration;

    const PICTURE: Size = Size {
        width: 640,
        height: 360,
    };

    /// What `ffprobe` says of the video, one value to a line.
    fn probed(file: &std::path::Path, entries: &str) -> Option<Vec<String>> {
        let answer = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_entries",
                entries,
                "-of",
                "default=nw=1:nk=1",
            ])
            .arg(file)
            .output()
            .ok()?;
        assert!(answer.status.success());
        Some(
            String::from_utf8(answer.stdout)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect(),
        )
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
        let folder = tempfile::tempdir().unwrap();
        for nvidia in [true, false] {
            let path = folder.path().join(format!("{nvidia}.mp4"));
            let output = File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let first = offer(&gpu, device, PICTURE);
            let mut route = match Graphics::open(first.dmabuf.as_ref().unwrap(), PICTURE, output) {
                Ok(route) => route,
                Err(error) => return gpu::tests::skipped(error),
            };
            if !nvidia {
                route.way = Way::Readback(Box::new(PictureReader::new(&route.gpu, PICTURE).unwrap()), None);
            } else if matches!(route.way, Way::Readback(..)) {
                continue;
            }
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
                route.emit(frames).unwrap();
            }
            Box::new(route)
                .finish(Instant::now() + Duration::from_secs(20))
                .unwrap();
            let Some(video) = probed(
                &path,
                "stream=profile,width,height,color_range,color_space,color_transfer,color_primaries,r_frame_rate,nb_read_frames",
            ) else {
                return gpu::tests::skipped("no ffprobe");
            };
            for value in ["High", "640", "360", "tv", "bt709", "60/1", "91"] {
                assert!(
                    video.iter().any(|line| line == value),
                    "{nvidia}: {value} is not in {video:?}"
                );
            }
            let times = probed(&path, "frame=pts_time").unwrap();
            for (frame, time) in (0u32..).zip(&times) {
                let due = f64::from(frame) / f64::from(RATE);
                assert!(
                    (time.parse::<f64>().unwrap() - due).abs() < 0.001,
                    "{nvidia}: frame {frame} is at {time}"
                );
            }
        }
    }

    #[test]
    fn a_device_that_is_not_there_leaves_ordinary_memory() {
        let mut route = Fitting::new(tempfile::tempfile().unwrap());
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
