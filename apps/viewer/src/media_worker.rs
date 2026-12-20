// SPDX-License-Identifier: MIT
use crate::{child, image_document};
use serde::Deserialize;
use std::{
    ffi::OsString,
    fs::File,
    io::Cursor,
    os::fd::AsRawFd,
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const FORMATS: &str = "mov,matroska,avi,mpeg,mpegts,asf,ogg,flac,wav,aac,mp3,opus,aiff";
const INPUT: &str = "/proc/self/fd/0";
const MAX_FRAME: u64 = 161 << 20;

enum FrameOutput {
    Original,
    Quote,
    Preview(u32, u32),
}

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
        let max = Duration::from_secs(12);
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
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    avg_frame_rate: Option<String>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    tags: StreamTags,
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

#[derive(Debug, Default, Deserialize)]
struct StreamTags {
    language: Option<String>,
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

impl Stream {
    fn oriented_size(&self) -> Option<(u32, u32)> {
        let (mut w, mut h) = (self.width?, self.height?);
        if self
            .side_data_list
            .iter()
            .any(|side| side.rotation.is_some_and(|r| r.rem_euclid(180) == 90))
        {
            std::mem::swap(&mut w, &mut h);
        }
        Some((w, h))
    }
}

impl Info {
    pub(crate) fn duration(&self) -> Option<u64> {
        milliseconds(self.format.duration.as_ref()?.parse().ok()?).filter(|&ms| ms > 0)
    }

    pub(crate) fn seek_tolerance_ms(&self) -> u64 {
        let Some(video) = self.video() else { return 50 };
        video
            .avg_frame_rate
            .as_deref()
            .and_then(|rate| rate.split_once('/'))
            .and_then(|(frames, seconds)| {
                let frames = frames.parse::<u32>().ok()?;
                let seconds = seconds.parse::<u32>().ok()?;
                (frames > 0 && seconds > 0).then(|| (u64::from(seconds) * 1000).div_ceil(u64::from(frames)))
            })
            .unwrap_or(100)
            .clamp(1, 1000)
    }

    pub(crate) fn video(&self) -> Option<&Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0)
            .max_by_key(|stream| (stream.disposition.default, std::cmp::Reverse(stream.index)))
    }

    pub(crate) fn audio_tracks(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.codec_type == "audio")
    }
    pub(crate) fn stream_language(stream: &Stream) -> Option<&str> {
        stream.tags.language.as_deref()
    }
    pub(crate) fn subtitle_tracks(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.codec_type == "subtitle")
    }
    pub(crate) fn default_audio(&self) -> usize {
        self.audio_tracks()
            .position(|s| s.disposition.default != 0)
            .unwrap_or(0)
    }

    pub(crate) fn text_subtitles(&self) -> impl Iterator<Item = (u32, &Stream)> {
        self.subtitle_tracks()
            .enumerate()
            .filter_map(|(index, stream)| (!Self::bitmap(stream)).then_some((index as u32 + 1, stream)))
    }

    fn bitmap(stream: &Stream) -> bool {
        matches!(
            stream.codec_name.as_deref(),
            Some("hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub")
        )
    }

    pub(crate) fn bitmap_subtitles(&self) -> bool {
        self.subtitle_tracks().any(Self::bitmap)
    }

    pub(crate) fn demuxer(&self) -> &str {
        self.format.format_name.split(',').next().unwrap_or_default()
    }

    pub(crate) fn render_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.video()?.oriented_size()?;
        let edge = w.max(h);
        let scale = |n: u32| (u64::from(n) * 1920 / u64::from(edge.max(1920))).max(1) as u32;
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
            if stream.codec_type == "video"
                && (stream.width.unwrap_or_default() == 0 || stream.height.unwrap_or_default() == 0)
            {
                return Err("The video has no dimensions.".into());
            }
        }
        info.chapters.retain(|c| {
            let time = |s: &str| s.parse().ok().and_then(milliseconds);
            matches!((time(&c.start_time),time(&c.end_time)),(Some(start),Some(end)) if end >= start)
        });
        info.chapters
            .sort_by_key(|c| c.start_time.parse().ok().and_then(milliseconds));
        Ok(info)
    }
}

fn run_command(program: &str, args: &[&str], file: &File, limit: u64, read: ReadLimits<'_>) -> Result<Vec<u8>, String> {
    let cancelled = read.cancelled;
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Reading stopped.".into());
    }
    let args = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        FORMATS,
        "-threads",
        "2",
    ]
    .into_iter()
    .chain(args.iter().copied())
    .map(OsString::from)
    .collect::<Vec<_>>();
    let limits = child::Limits {
        memory: 1 << 30,
        cpu_seconds: 10,
        output: limit,
        wall: read.remaining()?,
    };
    child::run_bounded_with_input(program, &args, limits, Some(file), cancelled).map_err(|failure| match failure {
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
        let target = crowbar_fs::FileTarget::inspect(path).map_err(|error| error.to_string())?;
        let (file, _) =
            crowbar_fs::open_regular_nonblock(path, None).map_err(|e| format!("Choose a regular media file. {e}"))?;
        let args = [
            "-of",
            "json",
            "-show_entries",
            concat!(
                "format=format_name,start_time,duration:stream=index,codec_name,codec_type,width,height,avg_frame_rate:",
                "stream_disposition=attached_pic,default:stream_tags=language:stream_side_data=rotation:",
                "chapter=start_time,end_time:chapter_tags=title"
            ),
            "-i",
            INPUT,
        ];
        let info = Info::parse(&run_command(
            "ffprobe",
            &args,
            &file,
            2 << 20,
            ReadLimits::new(cancelled),
        )?)?;
        target.verify().map_err(|_| "The file changed while opening.")?;
        Ok(Self { file, target, info })
    }

    pub(crate) fn descriptor_path(&self) -> String {
        format!("/proc/self/fd/{}", self.file.as_raw_fd())
    }

    pub(crate) fn frame(&self, at: f64, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        self.extract(at, FrameOutput::Original, ReadLimits::new(cancelled))
    }

    pub(crate) fn quote_frame(&self, at: f64, deadline: Instant, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        self.extract(
            at,
            FrameOutput::Quote,
            ReadLimits {
                cancelled,
                deadline: Some(deadline),
            },
        )
    }

    pub(crate) fn thumbnail(&self, edge: u32, cancelled: &AtomicBool) -> Result<image::RgbaImage, String> {
        let png = self.extract(0., FrameOutput::Preview(edge, edge), ReadLimits::new(cancelled))?;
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
                    FrameOutput::Preview(144, 90),
                    ReadLimits::new(cancelled),
                )?;
                Ok((at, decode(&png)?))
            })
            .collect()
    }

    fn extract(&self, at: f64, output: FrameOutput, read: ReadLimits<'_>) -> Result<Vec<u8>, String> {
        let video = self.info.video().ok_or("Choose a video to capture a frame.")?;
        milliseconds(at).ok_or("Invalid frame time.")?;
        let position = if at == 0. {
            0.
        } else {
            self.frame_time(video, at, read)?
        };
        self.png_at(video, position, output, read)
    }

    fn frame_time(&self, video: &Stream, at: f64, read: ReadLimits<'_>) -> Result<f64, String> {
        let start = self
            .info
            .format
            .start_time
            .as_ref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or_default();
        let args = [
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
        ];
        let timestamps = run_command("ffprobe", &args, &self.file, 256 << 10, read)?;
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

    fn png_at(&self, video: &Stream, at: f64, output: FrameOutput, read: ReadLimits<'_>) -> Result<Vec<u8>, String> {
        let seek = format!("{at:.6}");
        let stream = format!("0:{}", video.index);
        let mut args = vec![
            "-nostdin",
            "-filter_threads",
            "1",
            "-ss",
            &seek,
            "-i",
            INPUT,
            "-map",
            &stream,
            "-frames:v",
            "1",
            "-threads",
            "1",
        ];
        let (bounds, limit) = match output {
            FrameOutput::Original => (None, MAX_FRAME),
            FrameOutput::Preview(width, height) => (Some((width, height)), 512 << 10),
            FrameOutput::Quote => {
                args.extend(["-pix_fmt", "rgba"]);
                let (w, h) = video.oriented_size().ok_or("Missing video dimensions.")?;
                let target = crowbar_ui::quote::dimensions(w, h);
                ((target != (w, h)).then_some(target), 16 << 20)
            }
        };
        let scale;
        if let Some((width, height)) = bounds {
            scale = if matches!(output, FrameOutput::Quote) {
                format!("scale={width}:{height}")
            } else {
                format!("scale={width}:{height}:force_original_aspect_ratio=decrease")
            };
            args.extend(["-vf", &scale]);
        }
        args.extend(["-map_metadata", "-1", "-c:v", "png", "-f", "image2pipe", "pipe:1"]);
        let png = run_command("ffmpeg", &args, &self.file, limit, read)?;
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

#[cfg(test)]
mod tests {
    use super::Info;

    #[test]
    fn chapter_navigation_follows_time_even_when_the_container_is_unordered() {
        let info = Info::parse(
            br#"{
                "streams":[{"index":0,"codec_type":"audio"}],
                "format":{"format_name":"matroska","duration":"25"},
                "chapters":[
                    {"start_time":"10.5","end_time":"25"},
                    {"start_time":"0","end_time":"2"},
                    {"start_time":"2","end_time":"10.5"}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(
            info.chapters.iter().map(|c| c.start_time.as_str()).collect::<Vec<_>>(),
            ["0", "2", "10.5"]
        );
    }

    #[test]
    fn skipping_bitmap_subtitles_preserves_player_ids_and_default_audio() {
        let info = Info::parse(
            br#"{
            "streams":[
                {"index":0,"codec_type":"audio"},
                {"index":1,"codec_type":"subtitle","codec_name":"dvd_subtitle"},
                {"index":2,"codec_type":"audio","disposition":{"default":1}},
                {"index":3,"codec_type":"subtitle","codec_name":"ass"}
            ],
            "format":{"format_name":"matroska","duration":"10"}
        }"#,
        )
        .unwrap();
        assert_eq!(info.default_audio(), 1);
        assert!(info.bitmap_subtitles());
        assert_eq!(info.text_subtitles().map(|(id, _)| id).collect::<Vec<_>>(), [2]);
    }

    proptest::proptest! {
        #[test]
        fn large_video_metadata_keeps_native_dimensions_and_bounds_the_render(
            width in 16_385u32..=u32::MAX, height in 1u32..=u32::MAX,
        ) {
            let data = serde_json::json!({
                "streams": [{"index": 0, "codec_type": "video", "width": width, "height": height}],
                "format": {"format_name": "matroska", "duration": "10"}
            });
            let info = Info::parse(data.to_string().as_bytes()).unwrap();
            assert_eq!(info.video().unwrap().oriented_size(), Some((width, height)));
            let (w, h) = info.render_size().unwrap();
            assert_eq!(w.max(h), 1920);
            assert!(w.min(h) > 0);
        }
    }

    #[test]
    fn ffprobe_global_indices_are_mapped_to_type_local_player_ids() {
        let info = Info::parse(
            br#"{"streams":[{"index":0,"codec_type":"audio"},{"index":4,"codec_type":"subtitle"},{"index":7,"codec_type":"audio"}],"format":{"format_name":"matroska","duration":"10"}}"#,
        )
        .unwrap();
        let audio = info
            .audio_tracks()
            .enumerate()
            .map(|(id, _)| id as u32 + 1)
            .collect::<Vec<_>>();
        let subtitles = info
            .subtitle_tracks()
            .enumerate()
            .map(|(id, _)| id as u32 + 1)
            .collect::<Vec<_>>();
        assert_eq!(audio, [1, 2]);
        assert_eq!(subtitles, [1]);
    }
}
