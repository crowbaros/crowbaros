// SPDX-License-Identifier: MIT
use crate::{child, image_document};
use serde::Deserialize;
use std::{
    ffi::OsString, fs::File, io::Cursor, os::fd::AsRawFd, path::Path, process::Command, sync::atomic::AtomicBool,
    time::Duration,
};

const FORMATS: &str = "mov,matroska,avi,mpeg,mpegts,asf,ogg,flac,wav,aac,mp3,opus,aiff";
const INPUT: &str = "/proc/self/fd/0";
const MAX_INPUT: u64 = 256 << 30;
const MAX_FRAME: u64 = 161 << 20;

pub(crate) struct Source {
    file: File,
    pub(crate) info: Info,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Info {
    pub(crate) streams: Vec<Stream>,
    #[serde(default)]
    pub(crate) chapters: Vec<Chapter>,
    format: Format,
}

#[derive(Debug, Deserialize)]
struct Format {
    format_name: String,
    start_time: Option<String>,
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Stream {
    pub(crate) index: u32,
    pub(crate) codec_type: String,
    pub(crate) codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Debug, Default, Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
    #[serde(default)]
    default: u8,
}

#[derive(Debug, Deserialize)]
struct SideData {
    rotation: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Chapter {
    pub(crate) start_time: String,
    pub(crate) end_time: String,
    #[serde(default)]
    pub(crate) tags: Tags,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Tags {
    pub(crate) title: Option<String>,
}

pub(crate) fn milliseconds(value: f64) -> Option<u64> {
    (value.is_finite() && (0.0..=9_000_000_000.0).contains(&value)).then(|| (value * 1000.).round() as u64)
}

impl Info {
    pub(crate) fn duration(&self) -> Option<u64> {
        milliseconds(self.format.duration.as_ref()?.parse().ok()?).filter(|&ms| ms > 0)
    }

    pub(crate) fn video(&self) -> Option<&Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0)
            .max_by_key(|stream| (stream.disposition.default, std::cmp::Reverse(stream.index)))
    }

    pub(crate) fn demuxer(&self) -> &str {
        self.format.format_name.split(',').next().unwrap_or_default()
    }

    pub(crate) fn render_size(&self) -> Option<(u32, u32)> {
        let video = self.video()?;
        let (mut w, mut h) = (video.width?, video.height?);
        if video
            .side_data_list
            .iter()
            .any(|side| side.rotation.is_some_and(|r| r.rem_euclid(180) == 90))
        {
            std::mem::swap(&mut w, &mut h);
        }
        let edge = w.max(h);
        let scale = |n: u32| (n * 1920 / edge.max(1920)).max(1);
        Some((scale(w), scale(h)))
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut info: Self = serde_json::from_slice(bytes).map_err(|_| "Could not read media information.")?;
        if !FORMATS.split(',').any(|f| f == info.demuxer()) || info.streams.len() > 256 || info.chapters.len() > 4096 {
            return Err("Unsupported media format or too many tracks or chapters.".into());
        }
        if info.video().is_none() && !info.streams.iter().any(|s| s.codec_type == "audio") {
            return Err("No playable audio or video.".into());
        }
        for stream in &info.streams {
            if stream.codec_type == "video" {
                image_document::check_dimensions(stream.width.unwrap_or_default(), stream.height.unwrap_or_default())?;
            }
        }
        info.chapters.retain(|c| {
            let time = |s: &str| s.parse().ok().and_then(milliseconds);
            matches!((time(&c.start_time),time(&c.end_time)),(Some(start),Some(end)) if end >= start)
        });
        Ok(info)
    }
}

fn input(command: &mut Command, file: &File) -> Result<(), String> {
    command
        .stdin(file.try_clone().map_err(|e| e.to_string())?)
        .env_remove("FFREPORT")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            FORMATS,
            "-threads",
            "2",
        ]);
    Ok(())
}

fn run_command(command: Command, file: &File, limit: u64, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let args = command.get_args().map(OsString::from).collect::<Vec<_>>();
    let limits = child::Limits {
        memory: 1 << 30,
        cpu_seconds: 10,
        output: limit,
        wall: Duration::from_secs(12),
    };
    child::run_bounded_with_input(&program, &args, limits, Some(file), cancelled).map_err(|failure| match failure {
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
        let (file, _) = crowbar_fs::open_regular_nonblock(path, Some(MAX_INPUT))
            .map_err(|e| format!("Choose a regular media file up to 256 GiB. {e}"))?;
        let mut command = Command::new("ffprobe");
        input(&mut command, &file)?;
        command.args([
            "-of",
            "json",
            "-show_entries",
            concat!(
                "format=format_name,start_time,duration:stream=index,codec_name,codec_type,width,height:",
                "stream_disposition=attached_pic,default:stream_side_data=rotation:",
                "chapter=start_time,end_time:chapter_tags=title"
            ),
            "-i",
            INPUT,
        ]);
        let info = Info::parse(&run_command(command, &file, 2 << 20, cancelled)?)?;
        Ok(Self { file, info })
    }

    pub(crate) fn descriptor_path(&self) -> String {
        format!("/proc/self/fd/{}", self.file.as_raw_fd())
    }

    pub(crate) fn frame(&self, at: f64, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        self.extract(at, false, cancelled)
    }

    pub(crate) fn strip(&self, cancelled: &AtomicBool) -> Result<Vec<(u64, image::RgbaImage)>, String> {
        let duration = self.info.duration().ok_or("No duration for previews.")?;
        let count = duration.div_ceil(1000).min(6);
        (0..count)
            .map(|i| {
                let at = i * duration / count;
                let png = self.extract(at as f64 / 1000., true, cancelled)?;
                Ok((at, decode(&png)?))
            })
            .collect()
    }

    fn extract(&self, at: f64, preview: bool, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        let video = self.info.video().ok_or("Choose a video to capture a frame.")?;
        milliseconds(at).ok_or("Invalid frame time.")?;
        let position = if at == 0. {
            0.
        } else {
            self.frame_time(video, at, cancelled)?
        };
        let png = self.png_at(video, position, preview, cancelled)?;
        if png.is_empty() {
            return Err("No video frame at this position.".into());
        }
        Ok(png)
    }

    fn frame_time(&self, video: &Stream, at: f64, cancelled: &AtomicBool) -> Result<f64, String> {
        let start = self
            .info
            .format
            .start_time
            .as_ref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or_default();
        let mut probe = Command::new("ffprobe");
        input(&mut probe, &self.file)?;
        probe.args([
            "-select_streams",
            &video.index.to_string(),
            "-read_intervals",
            &format!("{:.6}%{:.6}", start + at, start + at + 2.),
            "-show_entries",
            "packet=pts_time",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            "-i",
            INPUT,
        ]);
        let timestamps = worker::run(probe, 256 << 10, cancelled)?;
        let missing = "No video frame at this position.";
        std::str::from_utf8(&timestamps)
            .map_err(|_| missing)?
            .lines()
            .filter_map(|value| value.parse::<f64>().ok())
            .map(|pts| pts - start)
            .filter(|pts| *pts >= 0. && *pts <= at + 0.000_000_5)
            .max_by(f64::total_cmp)
            .ok_or_else(|| missing.into())
    }

    fn png_at(&self, video: &Stream, at: f64, preview: bool, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        let mut command = Command::new("ffmpeg");
        input(&mut command, &self.file)?;
        command.args([
            "-nostdin",
            "-filter_threads",
            "1",
            "-ss",
            &format!("{at:.6}"),
            "-i",
            INPUT,
            "-map",
            &format!("0:{}", video.index),
            "-frames:v",
            "1",
            "-threads",
            "1",
        ]);
        if preview {
            command.args(["-vf", "scale=144:90:force_original_aspect_ratio=decrease"]);
        }
        command.args(["-map_metadata", "-1", "-c:v", "png", "-f", "image2pipe", "pipe:1"]);
<<<<<<< HEAD
        let png = run_command(
            command,
            &self.file,
            if preview { 128 << 10 } else { MAX_FRAME },
            cancelled,
        )?;
        if png.is_empty() {
            return Err("No video frame at this position.".into());
        }
        Ok(png)
=======
        worker::run(command, if preview { 128 << 10 } else { MAX_FRAME }, cancelled)
>>>>>>> a58c03d (fix(apps): capture the last displayed video frame through end of playback)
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
