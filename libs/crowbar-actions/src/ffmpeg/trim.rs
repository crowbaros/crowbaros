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
/// How far past the last frame asked for to look for the one after it.
const LOOK_AHEAD: u64 = 1_000_000;
/// More than a rounded time is off by.
const HAIR: u64 = 500;
/// The most threads that keep a 4K encoder within [`writing`]'s memory.
const MOST_THREADS: usize = 8;
const FULL_HD: u64 = 1920 * 1088;
/// Frames from one key frame to the next, so that any one of them is soon read.
const BETWEEN_KEYS: &str = "120";
/// The most silence, in microseconds, that a track without sound of its own gets.
const MADE_UP: u64 = 1_000_000;
/// How long before a key frame to enter, so that a seek does not land after it.
const EARLY: u64 = 1_000_000;

/// What a run that writes `kept` microseconds of a video of `bytes` may use. It has
/// no limit on time but [`STALLED`], which `wall` holds. A file can say that it is
/// a day long and hold next to nothing, so the work is bounded by what it holds too.
pub fn writing(kept: u64, bytes: u64) -> Limits {
    let long = kept / 1_000_000 * 300;
    let large = bytes / 1024 * 50;
    Limits {
        memory: 6 << 30,
        cpu_seconds: long.min(large).saturating_add(600),
        wall: STALLED,
    }
}

/// The most bytes that a shorter copy of a video of `bytes` may take.
pub fn most_bytes(bytes: u64) -> u64 {
    bytes.saturating_mul(40).saturating_add(256 << 20)
}

/// What reading one frame of a written video may use. It can be [`BETWEEN_KEYS`]
/// frames past the one a decoder begins with.
pub const CHECKING: Limits = Limits {
    memory: 2 << 30,
    cpu_seconds: 240,
    wall: Duration::from_secs(120),
};

/// One frame of a video: when the one before it begins, when it does, when the next
/// one does, whether a decoder can begin with it, and when the last one begins that a
/// decoder of it can begin with, or 0 if that is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub before: u64,
    pub start: u64,
    pub end: u64,
    pub key: bool,
    pub enter: u64,
}

/// How to have `ffprobe` list the frames of a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    /// By the times the file gives its packets.
    Packets,
    /// By decoding them, for a file that gives some packets no time. A decoder may
    /// give the very last none, which is then a frame after the one before it.
    Decoded,
}

/// Whether a list of [`Listing::Packets`] has frames without a time.
pub fn lacks_times(printed: &[u8]) -> bool {
    printed.starts_with(b"N/A") || printed.windows(4).any(|bytes| bytes == b"\nN/A")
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

/// What a writer is to make: everything from one frame to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub first: Frame,
    pub last: Frame,
}

impl Cut {
    pub fn kept(self) -> Kept {
        Kept {
            start: self.first.start,
            end: self.last.end,
        }
    }
}

/// A moment that is surely after one time and not after the next, however close they are.
fn between(earlier: u64, later: u64) -> u64 {
    later.saturating_sub(margin(earlier, later))
}

/// How far from `later` a time can be and still be nearer to it than to `earlier`. What
/// a program rounds is off by less, unless the frames themselves are closer.
pub fn margin(earlier: u64, later: u64) -> u64 {
    if later > earlier {
        ((later - earlier) / 2).min(HAIR)
    } else {
        HAIR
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

    /// Whether its colors are red, green and blue, which no player of the copy takes.
    fn is_rgb(&self) -> bool {
        self.pix_fmt.as_deref().is_some_and(|format| {
            ["rgb", "bgr", "gbr"].iter().any(|colors| format.contains(colors)) || format == "pal8"
        })
    }

    /// Whether `ffmpeg` can decode this sound. It names no format of samples for a
    /// track that it knows no decoder of, as a phone's spatial one.
    fn is_heard(&self) -> bool {
        self.sample_fmt.as_deref().is_some_and(|format| format != "unknown")
    }

    fn ticks(&self) -> Option<u32> {
        self.time_base.as_deref()?.strip_prefix("1/")?.parse().ok()
    }
}

impl Info {
    /// Whether a shorter copy can be made: it has a picture that moves and a known length.
    pub fn can_trim(&self) -> bool {
        self.video().is_some()
            && self.duration().is_some_and(|ms| ms > self.seek_tolerance_ms())
            && !self.hides_its_times()
    }

    /// Whether nothing says when its frames are shown. An AVI has none of their times,
    /// and with frames out of order players come to different ones.
    pub fn hides_its_times(&self) -> bool {
        self.demuxer() == "avi"
            && self
                .video()
                .is_some_and(|video| video.has_b_frames.is_some_and(|n| n > 0))
    }

    /// Whether a seek in it lands after the key frame that comes before the time.
    pub fn is_entered_late(&self) -> bool {
        matches!(self.demuxer(), "mpegts" | "mpeg")
    }

    /// The tracks of sound that a shorter copy has.
    pub fn kept_sound(&self) -> impl Iterator<Item = &Stream> {
        self.audio_tracks().filter(|track| track.is_heard())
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

    /// How long a frame usually lasts, for one whose length nothing says.
    fn usual_length(&self) -> u64 {
        self.video()
            .and_then(|video| video.avg_frame_rate.as_deref()?.split_once('/'))
            .and_then(|(frames, seconds)| Some((frames.parse::<u64>().ok()?, seconds.parse::<u64>().ok()?)))
            .and_then(|(frames, seconds)| (seconds.checked_mul(1_000_000)? + frames / 2).checked_div(frames))
            .unwrap_or(100_000)
            .clamp(1_000, 1_000_000)
    }

    /// [`super::FFPROBE`]'s arguments to print the frames from the key frame at or
    /// before `from` to `to`, which [`Info::frames`] reads. From 0 it is every frame
    /// from the first, whether a decoder can begin with it or not.
    pub fn frames_args(&self, from: u64, to: u64, listing: Listing) -> Result<Vec<OsString>, String> {
        let video = self.video().ok_or(NO_VIDEO)?;
        let begin = if from == 0 {
            String::new()
        } else {
            seconds(self.at(from))
        };
        let interval = format!("{begin}%{}", seconds(self.at(to).saturating_add_unsigned(LOOK_AHEAD)));
        let entries = match listing {
            Listing::Packets => "packet=pts_time,duration_time,flags",
            Listing::Decoded => "frame=key_frame,best_effort_timestamp_time",
        };
        Ok(reading([
            "-select_streams",
            &video.index.to_string(),
            "-read_intervals",
            &interval,
            "-show_entries",
            entries,
            "-of",
            "csv=p=0",
            "-i",
            INPUT,
        ]))
    }

    /// The frames that begin by `to`, in order, from what [`Info::frames_args`]
    /// printed. They leave out what the file hides. A key frame that is hidden
    /// still lets a decoder begin.
    pub fn frames(&self, printed: &[u8], from: u64, to: u64, listing: Listing) -> Vec<Frame> {
        struct Listed {
            start: i64,
            lasts: u64,
            key: bool,
            hidden: bool,
        }
        let usual = self.usual_length();
        let mut previous = None::<i64>;
        let mut listed: Vec<Listed> = std::str::from_utf8(printed)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(',');
                let mut next = || fields.next();
                let (start, lasts, flags) = match listing {
                    Listing::Packets => (next()?, next()?, next()?),
                    Listing::Decoded => {
                        let key = if next()? == "1" { "K" } else { "" };
                        (next()?, "", key)
                    }
                };
                let start = match (micros(start), listing) {
                    (Some(start), _) => start.checked_sub(self.origin())?,
                    (None, Listing::Packets) => return None,
                    (None, Listing::Decoded) => previous?.checked_add_unsigned(usual)?,
                };
                previous = Some(start);
                Some(Listed {
                    start,
                    lasts: micros(lasts)
                        .and_then(|lasts| u64::try_from(lasts).ok())
                        .unwrap_or_default(),
                    key: flags.contains('K'),
                    hidden: flags.contains('D'),
                })
            })
            .collect();
        listed.sort_by_key(|frame| frame.start);
        if from > 0 && listing == Listing::Packets {
            let first = listed.iter().position(|frame| frame.key).unwrap_or(listed.len());
            listed.drain(..first);
        }
        listed.retain(|frame| !frame.hidden && frame.start >= 0);
        listed.dedup_by_key(|frame| frame.start);
        let start = |frame: &Listed| frame.start.unsigned_abs();
        let mut enter = 0;
        listed
            .iter()
            .enumerate()
            .map(|(i, frame)| {
                let lasts = if frame.lasts > 0 { frame.lasts } else { usual };
                if frame.key {
                    enter = start(frame);
                }
                Frame {
                    before: i.checked_sub(1).and_then(|i| listed.get(i)).map_or(0, start),
                    start: start(frame),
                    end: listed.get(i + 1).map_or(start(frame).saturating_add(lasts), start),
                    key: frame.key,
                    enter,
                }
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

    fn picture(&self, cut: Cut, format: &str) -> Result<String, String> {
        const HD: &str = "scale=out_color_matrix=bt709:out_range=tv,";
        const HD_TAGS: &str = ",setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709";
        let video = self.video().ok_or(NO_VIDEO)?;
        let (convert, tags) = if video.is_rgb() { (HD, HD_TAGS) } else { ("", "") };
        Ok(format!(
            "[0:{}]trim=start={}:end={},setpts=PTS-STARTPTS,{convert}pad=ceil(iw/2)*2:ceil(ih/2)*2,format={format}{tags}[v]",
            video.index,
            seconds(
                self.at(cut.first.start)
                    .saturating_sub_unsigned(margin(cut.first.before, cut.first.start))
            ),
            seconds(self.at(between(cut.last.start, cut.last.end))),
        ))
    }

    /// The sound of `input`, each track from the first kept frame to the end of the
    /// last. A late start and a gap are filled with silence. One with none there has a
    /// moment of it, since a track needs some.
    fn sound(&self, kept: Kept, input: usize) -> String {
        let (start, end) = (seconds(self.at(kept.start)), seconds(self.at(kept.end)));
        let length = seconds(i64::try_from(kept.length().min(MADE_UP)).unwrap_or(i64::MAX));
        self.kept_sound().enumerate().fold(String::new(), |mut graph, (n, track)| {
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
        for (n, track) in self.kept_sound().enumerate() {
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

    /// Opens the video a little before `enter`, the key frame that a decoder of what is
    /// kept begins with.
    fn from(enter: u64) -> Vec<OsString> {
        let early = enter.saturating_sub(EARLY);
        let mut args: Vec<OsString> = Vec::new();
        if early > 0 {
            args.extend(["-ss".into(), seconds(i64::try_from(early).unwrap_or(i64::MAX)).into()]);
        }
        args.extend(["-copyts", "-i", INPUT].map(OsString::from));
        args
    }

    /// Has the last frame last as long as it does in the original, where it may be
    /// followed by another or stay for a while.
    fn last_frame(cut: Cut) -> [OsString; 2] {
        let time = |time: u64| seconds(i64::try_from(time).unwrap_or(i64::MAX));
        let from = if cut.last.start > cut.first.start {
            between(cut.last.before, cut.last.start) - cut.first.start
        } else {
            0
        };
        let lasts = time(cut.last.end.saturating_sub(cut.last.start));
        let set = format!(
            "setts=duration=if(gte(PTS*TB\\,{})\\,{lasts}/TB\\,DURATION)",
            time(from)
        );
        ["-bsf:v".into(), set.into()]
    }

    /// [`super::FFMPEG`]'s arguments to encode all of what is kept to its standard
    /// output, reporting to the file `report`. No frame is out of order in it, since
    /// a container then takes the length of the last one from another.
    pub fn encode_args(&self, cut: Cut, threads: usize, report: &str) -> Result<Vec<OsString>, String> {
        let kept = cut.kept();
        let video = self.video().ok_or(NO_VIDEO)?;
        let pixels = u64::from(video.width.unwrap_or_default()) * u64::from(video.height.unwrap_or_default());
        let preset = if pixels <= FULL_HD { "veryfast" } else { "ultrafast" };
        let eight_bit = video.is_eight_bit();
        let threads = threads.to_string();
        let mut args = writer(report);
        args.extend(reading([]));
        args.extend(Self::from(cut.first.enter));
        let format = if eight_bit { "yuv420p" } else { "yuv420p10le" };
        args.extend([
            "-filter_complex".into(),
            (self.picture(cut, format)? + &self.sound(kept, 0)).into(),
        ]);
        args.extend(["-map", "[v]", "-fps_mode", "passthrough", "-enc_time_base:v", "filter"].map(OsString::from));
        args.extend(self.sound_options());
        args.extend(["-g", BETWEEN_KEYS].map(OsString::from));
        args.extend(Self::last_frame(cut));
        if eight_bit {
            args.extend(["-c:v", "libx264", "-preset", preset, "-crf", "20", "-bf", "0"].map(OsString::from));
        } else {
            let pools = format!("log-level=none:bframes=0:pools={threads}");
            args.extend(["-c:v", "libx265", "-preset", "ultrafast", "-crf", "20"].map(OsString::from));
            args.extend(["-tag:v", "hvc1", "-x265-params", &pools].map(OsString::from));
        }
        args.extend(["-threads", &threads].map(OsString::from));
        args.extend(finished());
        Ok(args)
    }

    /// [`super::FFMPEG`]'s arguments to encode the frames of `cut` alone to its
    /// standard output, as the recorder would have with `preset`.
    pub fn head_args(&self, cut: Cut, preset: &str, threads: usize) -> Result<Vec<OsString>, String> {
        let ticks = self.video().and_then(Stream::ticks).ok_or(NO_VIDEO)?.to_string();
        let mut args = writer("progress");
        args.extend(reading([]));
        args.extend(Self::from(cut.first.enter));
        args.extend(["-filter_complex".into(), self.picture(cut, "yuv420p")?.into()]);
        args.extend(["-map", "[v]", "-fps_mode", "passthrough", "-c:v", "libx264"].map(OsString::from));
        args.extend(["-preset", preset, "-crf", "23", "-x264-params", "8x8dct=1"].map(OsString::from));
        args.extend(["-profile:v", "high", "-bf", "0", "-g", "120"].map(OsString::from));
        args.extend(["-video_track_timescale", &ticks, "-threads", &threads.to_string()].map(OsString::from));
        args.extend(["-f", "mp4", "file:/proc/self/fd/1"].map(OsString::from));
        Ok(args)
    }

    /// The list that [`Info::join_args`] reads: the encoded frames up to `key`, then the
    /// video from that key frame to the last of `cut`.
    pub fn join_list(cut: Cut, key: Frame, encoded: &str) -> String {
        let from = |time: u64| seconds(i64::try_from(time).unwrap_or(i64::MAX));
        let into = margin(key.start, key.end);
        format!(
            "ffconcat version 1.0\nfile '{encoded}'\nduration {}\nfile '{INPUT}'\ninpoint {}\noutpoint {}\n",
            from(key.start.saturating_sub(cut.first.start).saturating_add(into)),
            from(key.start.saturating_add(into)),
            from(between(cut.last.start, cut.last.end)),
        )
    }

    /// [`super::FFMPEG`]'s arguments to copy the picture that `list` names and encode
    /// the sound to its standard output, reporting to the file `report`.
    pub fn join_args(&self, cut: Cut, list: &str, report: &str) -> Vec<OsString> {
        let kept = cut.kept();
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
            args.extend(Self::from(cut.first.enter));
            args.extend(["-filter_complex", sound.trim_start_matches(';')].map(OsString::from));
        }
        args.extend(["-map", "0:v:0"].map(OsString::from));
        args.extend(self.sound_options());
        args.extend(["-c:v", "copy"].map(OsString::from));
        args.extend(Self::last_frame(cut));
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
