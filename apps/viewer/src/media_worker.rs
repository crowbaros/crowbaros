// SPDX-License-Identifier: MIT
use crate::{child, image_document};
use crowbar_actions::ffmpeg::{self, FFMPEG, FFPROBE, READING, StillSize};
pub(crate) use crowbar_actions::ffmpeg::{Info, milliseconds};
use std::{
    ffi::OsString,
    fs::File,
    io::Cursor,
    os::fd::AsRawFd,
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
struct ReadLimits<'a> {
    cancelled: &'a AtomicBool,
    deadline: Option<Instant>,
}

impl<'a> ReadLimits<'a> {
    fn new(cancelled: &'a AtomicBool) -> Self {
        Self {
            cancelled,
            deadline: None,
        }
    }

    fn remaining(self) -> Result<Duration, String> {
        let max = READING.wall;
        let remaining = self
            .deadline
            .map_or(max, |end| end.saturating_duration_since(Instant::now()).min(max));
        if remaining.is_zero() {
            return Err("Could not capture the frame in time.".into());
        }
        Ok(remaining)
    }
}

pub(crate) struct Source {
    file: File,
    pub(crate) target: crowbar_fs::FileTarget,
    pub(crate) info: Info,
}

fn run_command(
    program: &str,
    args: &[OsString],
    file: &File,
    limit: u64,
    read: ReadLimits<'_>,
) -> Result<Vec<u8>, String> {
    let cancelled = read.cancelled;
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Reading stopped.".into());
    }
    let limits = child::Limits {
        memory: READING.memory,
        cpu_seconds: READING.cpu_seconds,
        output: limit,
        wall: read.remaining()?,
    };
    child::run_bounded_with_input(program, args, limits, Some(file), cancelled).map_err(|failure| match failure {
        child::Failure::Start(error) => format!("Cannot start {program}: {error}"),
        child::Failure::Exit => format!("{program} could not read the file within its limits."),
        child::Failure::Timeout => {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                "Reading stopped.".into()
            } else {
                format!("{program} took too long. Try a smaller file.")
            }
        }
        child::Failure::TooLarge => format!("{program} exceeded the output limit."),
        child::Failure::Wait(error) | child::Failure::Io(error) => format!("Cannot read {program}: {error}"),
    })
}

impl Source {
    pub(crate) fn open(path: &Path, cancelled: &AtomicBool) -> Result<Self, String> {
        Self::open_within(path, ReadLimits::new(cancelled))
    }

    pub(crate) fn open_before(path: &Path, deadline: Instant, cancelled: &AtomicBool) -> Result<Self, String> {
        Self::open_within(
            path,
            ReadLimits {
                cancelled,
                deadline: Some(deadline),
            },
        )
    }

    fn open_within(path: &Path, read: ReadLimits<'_>) -> Result<Self, String> {
        let target = crowbar_fs::FileTarget::inspect(path).map_err(|error| error.to_string())?;
        let (file, _) =
            crowbar_fs::open_regular_nonblock(path, None).map_err(|e| format!("Choose a regular media file. {e}"))?;
        let printed = run_command(FFPROBE, &ffmpeg::info_args(), &file, ffmpeg::MAX_INFO_BYTES, read)?;
        let info = Info::parse(&printed)?;
        target.verify().map_err(|_| "The file changed while opening.")?;
        Ok(Self { file, target, info })
    }

    pub(crate) fn descriptor_path(&self) -> String {
        format!("/proc/self/fd/{}", self.file.as_raw_fd())
    }

    pub(crate) fn frame(&self, at: f64, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        self.extract(at, StillSize::Original, ReadLimits::new(cancelled))
    }

    /// The frame at `at` seconds, scaled down to `edge` pixels along its longer side.
    pub(crate) fn still(
        &self,
        at: f64,
        edge: u32,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Vec<u8>, String> {
        let read = ReadLimits {
            cancelled,
            deadline: Some(deadline),
        };
        self.extract(at, StillSize::Edge(edge), read)
    }

    pub(crate) fn thumbnail(&self, edge: u32, cancelled: &AtomicBool) -> Result<image::RgbaImage, String> {
        let png = self.extract(0., StillSize::Within(edge, edge), ReadLimits::new(cancelled))?;
        decode(&png)
    }

    pub(crate) fn strip(&self, cancelled: &AtomicBool) -> Result<Vec<(u64, image::RgbaImage)>, String> {
        let duration = self.info.duration().ok_or("No duration for previews.")?;
        let count = duration.div_ceil(1000).clamp(3, 6).min(duration);
        (0..count)
            .map(|i| {
                let at = i * duration / count;
                let png = self.extract(
                    at as f64 / 1000.,
                    StillSize::Within(144, 90),
                    ReadLimits::new(cancelled),
                )?;
                Ok((at, decode(&png)?))
            })
            .collect()
    }

    fn extract(&self, at: f64, size: StillSize, read: ReadLimits<'_>) -> Result<Vec<u8>, String> {
        let position = if at == 0. {
            0.
        } else {
            let times = self.info.frame_times_args(at)?;
            let printed = run_command(FFPROBE, &times, &self.file, ffmpeg::MAX_FRAME_TIMES_BYTES, read)?;
            self.info.frame_time(&printed, at)?
        };
        let args = self.info.still_args(position, size)?;
        let png = run_command(FFMPEG, &args, &self.file, size.max_bytes(), read)?;
        if png.is_empty() {
            return Err("No video frame at this position.".into());
        }
        Ok(png)
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    let reader = || image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let (w, h) = reader().into_dimensions().map_err(|e| e.to_string())?;
    image_document::check_dimensions(w, h)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(image_document::MAX_PIXELS * 8);
    let mut decoder = reader();
    decoder.limits(limits);
    Ok(decoder.decode().map_err(|e| e.to_string())?.into_rgba8())
}
