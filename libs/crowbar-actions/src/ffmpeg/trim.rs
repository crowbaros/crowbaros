// SPDX-License-Identifier: MIT
//! A copy of a video without its start and end.
//!
//! A plain stream copy can begin only at a key frame, so it keeps up to a few
//! seconds of what was cut and hides them behind an edit list. The two ways here
//! leave nothing of it in the file. One encodes the whole of what is kept. The
//! other, [`Info::joins`], encodes the frames before the first key frame and
//! copies the rest, for a video whose parameter sets the encoder can repeat.
//!
//! Times are microseconds from the start of the file.

#[cfg(test)]
mod tests;

use super::{INPUT, Info, Limits, NO_VIDEO, Stream, reading};
use std::{ffi::OsString, fmt::Write, time::Duration};

/// How long a writer may go without writing before it is stopped.
pub const STALLED: Duration = Duration::from_secs(30);
/// The most bytes [`Info::frames_args`] may print.
pub const MAX_FRAMES_BYTES: u64 = 4 << 20;
/// The most bytes [`parameter_sets_args`] may print.
pub const MAX_PARAMETER_SETS_BYTES: u64 = 1 << 10;
/// The encoders of [`Info::head_args`] to try, by the presets that the recorder uses.
pub const PRESETS: [&str; 2] = ["veryfast", "ultrafast"];
/// How far past the end of what is kept the second to look for its next frame.
const LOOK_AHEAD: u64 = 1_000_000;
/// Less than the time between two frames and more than a rounded time is off by.
const HAIR: u64 = 500;
/// The most threads that keep a 4K encoder within [`writing`]'s memory.
const MOST_THREADS: usize = 8;
const FULL_HD: u64 = 1920 * 1088;

/// What a run that writes `kept` microseconds of video may use. It has no limit
/// on time but [`STALLED`], which `wall` holds.
pub fn writing(kept: u64) -> Limits {
    Limits {
        memory: 6 << 30,
        cpu_seconds: 600 + kept / 1_000_000 * 300,
        wall: STALLED,
    }
}

/// One frame of a video: when it begins, when the next one does, and whether a
/// decoder can begin with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub start: u64,
    pub end: u64,
    pub key: bool,
}

/// What of a video is kept: from the start of its first frame to the end of its last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    pub start: u64,
    pub end: u64,
}

impl Kept {
    pub fn length(self) -> u64 {
        self.end.saturating_sub(self.start)
    }
}

fn seconds(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let micros = micros.unsigned_abs();
    format!("{sign}{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

fn micros(seconds: &str) -> Option<i64> {
    let seconds: f64 = seconds.parse().ok()?;
    (seconds.is_finite() && seconds.abs() <= 9_000_000_000.).then(|| (seconds * 1_000_000.).round() as i64)
}

/// [`super::FFPROBE`]'s arguments to print the parameter sets a file states for
/// its first video, as [`parameter_sets`] reads them.
pub fn parameter_sets_args() -> Vec<OsString> {
    reading([
        "-select_streams",
        "v:0",
        "-show_data_hash",
        "sha256",
        "-show_entries",
        "stream=extradata_hash",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
        "-i",
        INPUT,
    ])
}

/// The SHA-256 of a file's parameter sets, from what [`parameter_sets_args`] printed.
pub fn parameter_sets(printed: &[u8]) -> Option<String> {
    let hash = std::str::from_utf8(printed).ok()?.trim();
    let digits = hash.strip_prefix("SHA256:")?;
    (digits.len() == 64 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| digits.to_ascii_lowercase())
}

/// How far a writer has come, from the end of what it reported: microseconds of
/// video written, or `None` before the first.
pub fn written(report: &str) -> Option<u64> {
    let whole = report.rfind('\n').map_or("", |end| &report[..end]);
    whole
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("out_time_us="))?
        .parse()
        .ok()
}

/// The threads to encode with, on a machine that has `processors`.
pub fn threads(processors: usize) -> usize {
    processors.clamp(1, MOST_THREADS)
}

fn writer(report: &str) -> Vec<OsString> {
    ["-nostdin", "-y", "-progress", report].map(OsString::from).into()
}

impl Stream {
    /// Whether its colors have eight bits, which is what H.264 is played with everywhere.
    fn is_eight_bit(&self) -> bool {
        self.pix_fmt.as_deref().is_none_or(|format| {
            let depth = format.trim_end_matches("le").trim_end_matches("be");
            depth.len() == format.len() || !["9", "10", "12", "14", "16"].iter().any(|bits| depth.ends_with(bits))
        })
    }

    fn ticks(&self) -> Option<u32> {
        self.time_base.as_deref()?.strip_prefix("1/")?.parse().ok()
    }
}

impl Info {
    /// Whether a shorter copy can be made: it has a picture that moves and a known length.
    pub fn can_trim(&self) -> bool {
        self.video().is_some() && self.duration().is_some_and(|ms| ms > self.seek_tolerance_ms())
    }

    pub fn length(&self) -> u64 {
        self.duration().unwrap_or_default().saturating_mul(1000)
    }

    fn origin(&self) -> i64 {
        (self.start() * 1_000_000.).round() as i64
    }

    fn at(&self, time: u64) -> i64 {
        self.origin().saturating_add(i64::try_from(time).unwrap_or(i64::MAX))
    }

    /// [`super::FFPROBE`]'s arguments to print the frames from the key frame at or
    /// before `from` to `to`, which [`Info::frames`] reads.
    pub fn frames_args(&self, from: u64, to: u64) -> Result<Vec<OsString>, String> {
        let video = self.video().ok_or(NO_VIDEO)?;
        let interval = format!(
            "{}%{}",
            seconds(self.at(from)),
            seconds(self.at(to).saturating_add_unsigned(LOOK_AHEAD))
        );
        Ok(reading([
            "-select_streams",
            &video.index.to_string(),
            "-read_intervals",
            &interval,
            "-show_entries",
            "packet=pts_time,duration_time,flags",
            "-of",
            "csv=p=0",
            "-i",
            INPUT,
        ]))
    }

    /// The frames that begin by `to`, in order, from what [`Info::frames_args`]
    /// printed. They begin with a key frame and leave out what the file hides.
    pub fn frames(&self, printed: &[u8], to: u64) -> Vec<Frame> {
        let mut found: Vec<(u64, u64, bool)> = std::str::from_utf8(printed)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(',');
                let start = micros(fields.next()?)?.checked_sub(self.origin())?;
                let lasts = fields.next().and_then(micros).unwrap_or_default();
                let flags = fields.next()?;
                (!flags.contains('D')).then_some(())?;
                Some((
                    u64::try_from(start).ok()?,
                    u64::try_from(lasts).ok()?,
                    flags.contains('K'),
                ))
            })
            .collect();
        found.sort_unstable();
        found.dedup_by_key(|frame| frame.0);
        let first = found.iter().position(|frame| frame.2).unwrap_or(found.len());
        let known = found.get(first..).unwrap_or_default();
        let usual = self.seek_tolerance_ms() * 1000;
        known
            .iter()
            .enumerate()
            .map(|(i, &(start, lasts, key))| Frame {
                start,
                end: known
                    .get(i + 1)
                    .map_or(start.saturating_add(if lasts > 0 { lasts } else { usual }), |next| {
                        next.0
                    }),
                key,
            })
            .take_while(|frame| frame.start <= to)
            .collect()
    }

    /// Whether [`Info::join_args`] can be tried: H.264 as the recorder writes it,
    /// in an MP4, with no frame out of order. Its parameter sets decide.
    pub fn joins(&self) -> bool {
        self.demuxer() == "mov"
            && self.origin() == 0
            && self.video().is_some_and(|video| {
                video.index == 0
                    && video.codec_name.as_deref() == Some("h264")
                    && video.pix_fmt.as_deref() == Some("yuv420p")
                    && video.has_b_frames == Some(0)
                    && video.ticks().is_some()
                    && video
                        .side_data_list
                        .iter()
                        .all(|side| side.rotation.is_none_or(|r| r == 0))
            })
    }

    fn picture(&self, kept: Kept, format: &str) -> Result<String, String> {
        let video = self.video().ok_or(NO_VIDEO)?;
        Ok(format!(
            "[0:{}]trim=start={}:end={},setpts=PTS-STARTPTS,crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0,format={format}[v]",
            video.index,
            seconds(self.at(kept.start).saturating_sub_unsigned(HAIR)),
            seconds(self.at(kept.end).saturating_sub_unsigned(HAIR)),
        ))
    }

    /// The sound of `input`, each track from the first kept frame to the end of the
    /// last, with silence where the track has none.
    fn sound(&self, kept: Kept, input: usize) -> String {
        let (start, end) = (seconds(self.at(kept.start)), seconds(self.at(kept.end)));
        let length = seconds(i64::try_from(kept.length()).unwrap_or(i64::MAX));
        self.audio_tracks().enumerate().fold(String::new(), |mut graph, (n, track)| {
            let _ = write!(
                graph,
                ";[{input}:{}]atrim=start={start}:end={end},asetpts=PTS-({start})/TB,aresample=async=1:first_pts=0,apad=whole_dur={length}[a{n}]",
                track.index
            );
            graph
        })
    }

    fn sound_options(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        for (n, track) in self.audio_tracks().enumerate() {
            args.extend(["-map".to_owned(), format!("[a{n}]")]);
            let rate = u64::from(track.channels.unwrap_or(2).clamp(1, 8)) * 96;
            args.extend([format!("-b:a:{n}"), format!("{rate}k")]);
            let is_default = if track.disposition.default == 0 { "0" } else { "default" };
            args.extend([format!("-disposition:a:{n}"), is_default.to_owned()]);
            let language = Self::stream_language(track)
                .filter(|tag| tag.len() <= 16 && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
            if let Some(language) = language {
                args.extend([format!("-metadata:s:a:{n}"), format!("language={language}")]);
            }
        }
        args.extend(["-c:a".to_owned(), "aac".to_owned()]);
        args.into_iter().map(OsString::from).collect()
    }

    /// From a second before what is kept, which is where a decoder is let begin.
    fn from(&self, kept: Kept) -> [OsString; 5] {
        let early = kept.start.saturating_sub(1_000_000);
        [
            "-ss".into(),
            seconds(early as i64).into(),
            "-copyts".into(),
            "-i".into(),
            INPUT.into(),
        ]
    }

    /// [`super::FFMPEG`]'s arguments to encode all of what is kept to its standard
    /// output, reporting to the file `report`.
    pub fn encode_args(&self, kept: Kept, threads: usize, report: &str) -> Result<Vec<OsString>, String> {
        let video = self.video().ok_or(NO_VIDEO)?;
        let pixels = u64::from(video.width.unwrap_or_default()) * u64::from(video.height.unwrap_or_default());
        let preset = if pixels <= FULL_HD { "veryfast" } else { "ultrafast" };
        let eight_bit = video.is_eight_bit();
        let threads = threads.to_string();
        let mut args = writer(report);
        args.extend(reading([]));
        args.extend(self.from(kept));
        let format = if eight_bit { "yuv420p" } else { "yuv420p10le" };
        args.extend([
            "-filter_complex".into(),
            (self.picture(kept, format)? + &self.sound(kept, 0)).into(),
        ]);
        args.extend(["-map", "[v]", "-fps_mode", "passthrough"].map(OsString::from));
        args.extend(self.sound_options());
        if eight_bit {
            args.extend(["-c:v", "libx264", "-preset", preset, "-crf", "20"].map(OsString::from));
        } else {
            let pools = format!("log-level=none:pools={threads}");
            args.extend(["-c:v", "libx265", "-preset", "ultrafast", "-crf", "20"].map(OsString::from));
            args.extend(["-tag:v", "hvc1", "-x265-params", &pools].map(OsString::from));
        }
        args.extend(["-threads", &threads].map(OsString::from));
        args.extend(finished());
        Ok(args)
    }

    /// [`super::FFMPEG`]'s arguments to encode the frames of `head` alone to its
    /// standard output, as the recorder would have with `preset`.
    pub fn head_args(&self, head: Kept, preset: &str, threads: usize) -> Result<Vec<OsString>, String> {
        let ticks = self.video().and_then(Stream::ticks).ok_or(NO_VIDEO)?.to_string();
        let mut args = writer("progress");
        args.extend(reading([]));
        args.extend(self.from(head));
        args.extend(["-filter_complex".into(), self.picture(head, "yuv420p")?.into()]);
        args.extend(["-map", "[v]", "-fps_mode", "passthrough", "-c:v", "libx264"].map(OsString::from));
        args.extend(["-preset", preset, "-crf", "23", "-x264-params", "8x8dct=1"].map(OsString::from));
        args.extend(["-profile:v", "high", "-bf", "0", "-g", "120"].map(OsString::from));
        args.extend(["-video_track_timescale", &ticks, "-threads", &threads.to_string()].map(OsString::from));
        args.extend(["-f", "mp4", "file:/proc/self/fd/1"].map(OsString::from));
        Ok(args)
    }

    /// The list that [`Info::join_args`] reads: the encoded `head`, then the video
    /// from the key frame that `head` ends at.
    pub fn join_list(kept: Kept, head: Kept, encoded: &str) -> String {
        let from = |time: u64| seconds(i64::try_from(time).unwrap_or(i64::MAX));
        format!(
            "ffconcat version 1.0\nfile '{encoded}'\nduration {}\nfile '{INPUT}'\ninpoint {}\noutpoint {}\n",
            from(head.length().saturating_add(HAIR)),
            from(head.end.saturating_add(HAIR)),
            from(kept.end.saturating_sub(HAIR)),
        )
    }

    /// [`super::FFMPEG`]'s arguments to copy the picture that `list` names and encode
    /// the sound to its standard output, reporting to the file `report`.
    pub fn join_args(&self, kept: Kept, list: &str, report: &str) -> Vec<OsString> {
        let mut args = writer(report);
        args.extend(
            [
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "concat,mov",
            ]
            .map(OsString::from),
        );
        args.extend(["-f", "concat", "-safe", "0", "-i", list].map(OsString::from));
        let sound = self.sound(kept, 1);
        if !sound.is_empty() {
            args.extend(reading([]));
            args.extend(self.from(kept));
            args.extend(["-filter_complex", sound.trim_start_matches(';')].map(OsString::from));
        }
        args.extend(["-map", "0:v:0"].map(OsString::from));
        args.extend(self.sound_options());
        args.extend(["-c:v", "copy"].map(OsString::from));
        args.extend(finished());
        args
    }
}

/// An ordinary MP4 with its index at the front, and nothing of the original's tags.
fn finished() -> [OsString; 9] {
    [
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-movflags",
        "+faststart",
        "-f",
        "mp4",
        "file:/proc/self/fd/1",
    ]
    .map(OsString::from)
}
