// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of `ffmpeg` and `ffprobe` to read a person's media, and
//! in [`trim`] to write a shorter copy of a video: their names, their command
//! lines, the limits they run under and what they print. It starts neither. The
//! caller runs them as the person under [`READING`] or [`trim::writing`], with
//! the open file as their standard input, and gives back what they printed.

pub mod trim;

use serde::Deserialize;
use std::{ffi::OsString, path::Path, time::Duration};

pub const FFMPEG: &str = "ffmpeg";
pub const FFPROBE: &str = "ffprobe";

const CONTAINERS: &str = "mov,matroska,avi,mpeg,mpegts,asf,ogg,flac,wav,aac,mp3,opus,aiff";
const INPUT: &str = "/proc/self/fd/0";
/// The longest edge the player draws.
const RENDER_EDGE: u32 = 1920;

/// What one run may use.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes of address space.
    pub memory: u64,
    pub cpu_seconds: u64,
    pub wall: Duration,
}

pub const READING: Limits = Limits {
    memory: 1 << 30,
    cpu_seconds: 10,
    wall: Duration::from_secs(12),
};
/// The most bytes [`info_args`] may print.
pub const MAX_INFO_BYTES: u64 = 2 << 20;
/// The most bytes [`Info::frame_times_args`] may print.
pub const MAX_FRAME_TIMES_BYTES: u64 = 256 << 10;

/// How large a still is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StillSize {
    /// As the video is shown.
    Original,
    /// At most this many pixels along its longer edge, and never enlarged.
    Edge(u32),
    /// As large as this box holds.
    Within(u32, u32),
}

impl StillSize {
    /// The most bytes a still of this size may take.
    pub fn max_bytes(self) -> u64 {
        match self {
            Self::Original => 161 << 20,
            Self::Edge(edge) => u64::from(edge).pow(2).saturating_mul(4).saturating_add(64 << 10),
            Self::Within(..) => 512 << 10,
        }
    }
}

fn reading<'a>(args: impl IntoIterator<Item = &'a str>) -> Vec<OsString> {
    [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        CONTAINERS,
        "-threads",
        "2",
    ]
    .into_iter()
    .chain(args)
    .map(OsString::from)
    .collect()
}

/// [`FFPROBE`]'s arguments to print what [`Info::parse`] reads.
pub fn info_args() -> Vec<OsString> {
    reading([
        "-of",
        "json",
        "-show_entries",
        concat!(
            "format=format_name,start_time,duration:stream=index,codec_name,codec_type,width,height,avg_frame_rate,",
            "pix_fmt,has_b_frames,time_base,channels,sample_fmt:",
            "stream_disposition=attached_pic,default:stream_tags=language:stream_side_data=rotation:",
            "chapter=start_time,end_time:chapter_tags=title"
        ),
        "-i",
        INPUT,
    ])
}

const NO_VIDEO: &str = "Choose a video to capture a frame.";
const NO_TIME: &str = "Invalid frame time.";
const NO_FRAME: &str = "No video frame at this position.";

/// [`FFMPEG`]'s arguments to write the picture at `input` to `output` as a PNG.
pub fn picture_args(input: &Path, output: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "2",
        "-protocol_whitelist",
        "file",
        "-i",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(input.as_os_str().to_owned());
    args.extend(
        [
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-pix_fmt",
            "rgba",
            "-f",
            "image2",
            "-update",
            "1",
            "-c:v",
            "png",
            "-y",
        ]
        .into_iter()
        .map(OsString::from),
    );
    args.push(output.as_os_str().to_owned());
    args
}

#[derive(Debug, Deserialize)]
pub struct Info {
    pub streams: Vec<Stream>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    format: Format,
}

#[derive(Debug, Deserialize)]
struct Format {
    format_name: String,
    start_time: Option<String>,
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Stream {
    pub index: u32,
    pub codec_type: String,
    pub codec_name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    avg_frame_rate: Option<String>,
    pix_fmt: Option<String>,
    has_b_frames: Option<u32>,
    time_base: Option<String>,
    channels: Option<u32>,
    sample_fmt: Option<String>,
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
pub struct Chapter {
    pub start_time: String,
    pub end_time: String,
    #[serde(default)]
    pub tags: Tags,
}

#[derive(Debug, Default, Deserialize)]
pub struct Tags {
    pub title: Option<String>,
}

pub fn milliseconds(value: f64) -> Option<u64> {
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
    pub fn duration(&self) -> Option<u64> {
        milliseconds(self.format.duration.as_ref()?.parse().ok()?).filter(|&ms| ms > 0)
    }

    pub fn seek_tolerance_ms(&self) -> u64 {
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

    pub fn video(&self) -> Option<&Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0)
            .max_by_key(|stream| (stream.disposition.default, std::cmp::Reverse(stream.index)))
    }

    pub fn audio_tracks(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.codec_type == "audio")
    }
    pub fn stream_language(stream: &Stream) -> Option<&str> {
        stream.tags.language.as_deref()
    }
    pub fn subtitle_tracks(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.codec_type == "subtitle")
    }
    pub fn default_audio(&self) -> usize {
        self.audio_tracks()
            .position(|s| s.disposition.default != 0)
            .unwrap_or(0)
    }

    pub fn text_subtitles(&self) -> impl Iterator<Item = (u32, &Stream)> {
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

    pub fn bitmap_subtitles(&self) -> bool {
        self.subtitle_tracks().any(Self::bitmap)
    }

    pub fn demuxer(&self) -> &str {
        self.format.format_name.split(',').next().unwrap_or_default()
    }

    pub fn render_size(&self) -> Option<(u32, u32)> {
        self.size_within(RENDER_EDGE)
    }

    fn size_within(&self, edge: u32) -> Option<(u32, u32)> {
        let (w, h) = self.video()?.oriented_size()?;
        let longest = u64::from(w.max(h).max(edge));
        let scale = |n: u32| (u64::from(n) * u64::from(edge) / longest).max(1) as u32;
        Some((scale(w), scale(h)))
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut info: Self = serde_json::from_slice(bytes).map_err(|_| "Could not read media information.")?;
        if !CONTAINERS.split(',').any(|f| f == info.demuxer()) || info.streams.len() > 256 || info.chapters.len() > 4096
        {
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

    fn start(&self) -> f64 {
        self.format
            .start_time
            .as_ref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or_default()
    }

    /// [`FFPROBE`]'s arguments to print the times of the frames near `at`
    /// seconds, which [`Info::frame_time`] reads.
    pub fn frame_times_args(&self, at: f64) -> Result<Vec<OsString>, String> {
        let video = self.video().ok_or(NO_VIDEO)?;
        milliseconds(at).ok_or(NO_TIME)?;
        let start = self.start();
        Ok(reading([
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
        ]))
    }

    /// When the frame shown at `at` seconds begins, from what
    /// [`Info::frame_times_args`] printed.
    pub fn frame_time(&self, printed: &[u8], at: f64) -> Result<f64, String> {
        let start = self.start();
        std::str::from_utf8(printed)
            .map_err(|_| NO_FRAME)?
            .lines()
            .filter_map(|value| value.parse::<f64>().ok())
            .map(|pts| pts - start)
            .filter(|pts| *pts >= 0. && *pts <= at + 0.000_000_5)
            .max_by(f64::total_cmp)
            .ok_or_else(|| NO_FRAME.into())
    }

    /// [`FFMPEG`]'s arguments to print the frame that begins at `at` seconds
    /// as a PNG of at most [`StillSize::max_bytes`].
    pub fn still_args(&self, at: f64, size: StillSize) -> Result<Vec<OsString>, String> {
        let video = self.video().ok_or(NO_VIDEO)?;
        milliseconds(at).ok_or(NO_TIME)?;
        let (seek, stream) = (format!("{at:.6}"), format!("0:{}", video.index));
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
        let scale = match size {
            StillSize::Original => None,
            StillSize::Within(width, height) => {
                Some(format!("scale={width}:{height}:force_original_aspect_ratio=decrease"))
            }
            StillSize::Edge(edge) => {
                args.extend(["-pix_fmt", "rgba"]);
                let shown = video.oriented_size();
                let (width, height) = self.size_within(edge).ok_or("Missing video dimensions.")?;
                (shown != Some((width, height))).then(|| format!("scale={width}:{height}"))
            }
        };
        if let Some(scale) = &scale {
            args.extend(["-vf", scale]);
        }
        args.extend(["-map_metadata", "-1", "-c:v", "png", "-f", "image2pipe", "pipe:1"]);
        Ok(reading(args))
    }

    /// Up to `count` moments in milliseconds, spread evenly from the first
    /// frame to the last. A video too short for that many has fewer.
    pub fn spread(&self, count: usize) -> Vec<u64> {
        let last = self
            .duration()
            .unwrap_or_default()
            .saturating_sub(self.seek_tolerance_ms());
        let gaps = (count as u64).saturating_sub(1).min(last / self.seek_tolerance_ms());
        (0..=gaps)
            .take(count)
            .map(|n| (u128::from(last) * u128::from(n) / u128::from(gaps.max(1))) as u64)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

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

    fn video(width: u32, height: u32, rate: &str, seconds: &str) -> Info {
        let data = serde_json::json!({
            "streams": [
                {"index": 0, "codec_type": "audio"},
                {"index": 3, "codec_type": "video", "width": width, "height": height, "avg_frame_rate": rate},
            ],
            "format": {"format_name": "mov,mp4", "duration": seconds, "start_time": "1.5"}
        });
        Info::parse(data.to_string().as_bytes()).unwrap()
    }

    fn after<'a>(args: &'a [OsString], option: &str) -> Option<&'a str> {
        let at = args.iter().position(|arg| arg == option)?;
        args.get(at + 1)?.to_str()
    }

    proptest! {
        #[test]
        fn moments_are_spread_evenly_from_the_first_frame_to_the_last(
            duration in prop_oneof![1..5_000_u64, 1..=9_000_000_000_000_u64], frames in 1..=240_u32, count in 0..12_usize,
        ) {
            let seconds = format!("{}.{:03}", duration / 1000, duration % 1000);
            let info = video(640, 480, &format!("{frames}/1"), &seconds);
            let frame = info.seek_tolerance_ms();
            let moments = info.spread(count);
            let last = duration.saturating_sub(frame);
            prop_assert_eq!(moments.len(), count.min((last / frame + 1) as usize));
            if let Some(first) = moments.first() {
                prop_assert_eq!(*first, 0);
            }
            if moments.len() > 1 {
                prop_assert_eq!(moments.last(), Some(&last));
                let gaps: Vec<_> = moments.windows(2).map(|pair| pair[1] - pair[0]).collect();
                prop_assert!(gaps.iter().all(|gap| *gap > 0 && gap.abs_diff(gaps[0]) <= 1), "{:?}", moments);
            }
        }

        #[test]
        fn the_frame_shown_is_the_last_to_begin_by_then(
            mut begins in proptest::collection::vec(0..20_000_u32, 0..30), at in 0..25_000_u32, noise in any::<bool>(),
        ) {
            let info = video(640, 480, "60/1", "30");
            let mut printed: String = begins.iter().map(|ms| format!("{:.3}\n", 1.5 + f64::from(*ms) / 1000.)).collect();
            if noise {
                printed.push_str("N/A\n0.5\n\n");
            }
            begins.retain(|begin| *begin <= at);
            let found = info.frame_time(printed.as_bytes(), f64::from(at) / 1000.);
            prop_assert_eq!(
                found.ok().and_then(milliseconds),
                begins.into_iter().max().map(u64::from)
            );
        }

        #[test]
        fn a_still_asked_for_by_its_edge_is_never_enlarged_or_empty(
            width in 1..=8192_u32, height in 1..=8192_u32, edge in 1..=1920_u32,
        ) {
            let info = video(width, height, "60/1", "30");
            let args = info.still_args(0., StillSize::Edge(edge)).unwrap();
            let (w, h) = after(&args, "-vf").map_or((width, height), |scale| {
                let (w, h) = scale.strip_prefix("scale=").unwrap().split_once(':').unwrap();
                (w.parse().unwrap(), h.parse().unwrap())
            });
            prop_assert!((1..=width).contains(&w) && (1..=height).contains(&h));
            prop_assert_eq!(w.max(h), width.max(height).min(edge));
            prop_assert!(StillSize::Edge(edge).max_bytes() > u64::from(w) * u64::from(h) * 4);
        }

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
    fn every_reader_takes_the_open_file_alone_and_no_other_protocol_or_container() {
        let info = video(640, 480, "60/1", "30");
        for args in [
            info_args(),
            info.frame_times_args(2.).unwrap(),
            info.still_args(2., StillSize::Original).unwrap(),
        ] {
            assert_eq!(after(&args, "-i"), Some("/proc/self/fd/0"));
            assert_eq!(args.iter().filter(|arg| *arg == "-i").count(), 1);
            assert_eq!(after(&args, "-protocol_whitelist"), Some("file"));
            assert!(after(&args, "-format_whitelist").unwrap().starts_with("mov,"));
        }
        let times = info.frame_times_args(2.).unwrap();
        assert_eq!(after(&times, "-select_streams"), Some("3"));
        assert_eq!(after(&times, "-read_intervals"), Some("3.500000%5.500000"));
        let still = info.still_args(2., StillSize::Original).unwrap();
        assert_eq!(
            (after(&still, "-map"), after(&still, "-ss")),
            (Some("0:3"), Some("2.000000"))
        );
        for at in [f64::NAN, -1., 1e12] {
            assert!(info.frame_times_args(at).is_err() && info.still_args(at, StillSize::Original).is_err());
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
