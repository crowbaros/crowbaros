// SPDX-License-Identifier: MIT
//! FFmpeg, which encodes raw frames and rewrites a finished recording. It is
//! handed open files and never the name of one.

use crate::pace::{By, RATE};
use crate::picture::Size;
use crate::sound::{self, Feed, Plug};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const FFMPEG: &str = "ffmpeg";
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How long after its first complaint an encoder may still start. One that
/// cannot open may stay, waiting for frames it will never encode.
const COMPLAINT_TIMEOUT: Duration = Duration::from_millis(700);
const STALL_TIMEOUT: Duration = Duration::from_secs(10);
const WAIT_SLICE: Duration = Duration::from_millis(50);
const PIPE_BYTES: usize = 1 << 20;
/// Evens out how loud a recording is, half a second at a time, and leaves room
/// below full scale. Without `altboundary` a recording shorter than the seven
/// seconds it looks across is left alone. A `threshold` would mute what is below
/// it, and with it the sound for seconds around every silence and at the end.
const EVEN: &str = "dynaudnorm=framelen=500:gausssize=15:peak=0.8:maxgain=8:altboundary=1";
const BT709: &str = "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709";
/// A video that plays up to where it stops, whatever stops it.
const FRAGMENTS: [&str; 9] = [
    "-movflags",
    "+empty_moov+default_base_moof+frag_keyframe",
    "-frag_duration",
    "500000",
    "-flush_packets",
    "1",
    "-f",
    "mp4",
    "pipe:1",
];
/// An access unit delimiter. It ends the picture before it, which FFmpeg would
/// otherwise hold until the next one comes.
const PICTURE_END: [u8; 6] = [0, 0, 0, 1, 9, 0xf0];
const PLAIN_PIXELS: u64 = 1920 * 1080;
const MANY_CORES: usize = 8;

/// An H.264 encoder to try.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Encoder {
    Nvenc,
    Vaapi(PathBuf),
    Software(&'static str),
}

/// The encoders on the GPUs whose devices are in a folder, best first.
pub(crate) fn hardware(devices: &Path) -> Vec<Encoder> {
    let mut nodes: Vec<PathBuf> = std::fs::read_dir(devices.join("dri"))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    devices
        .join("nvidiactl")
        .exists()
        .then_some(Encoder::Nvenc)
        .into_iter()
        .chain(nodes.into_iter().map(Encoder::Vaapi))
        .collect()
}

/// The encoder on the CPU, as fast as this much work asks for.
fn software(video: Size, cores: usize) -> Encoder {
    let pixels = u64::from(video.width) * u64::from(video.height);
    Encoder::Software(if pixels <= PLAIN_PIXELS && cores >= MANY_CORES {
        "veryfast"
    } else {
        "ultrafast"
    })
}

/// Start the first encoder that takes the first frame, writing to `output`:
/// one of `hardware`, or else the CPU. With it come those of `hardware` after
/// it, or nothing when it is the CPU.
pub(crate) fn start(
    video: Size,
    output: &File,
    first: &[u8],
    feed: &Feed,
    hardware: &[Encoder],
    by: By<'_>,
) -> io::Result<(Encoding, Option<Vec<Encoder>>)> {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let software = software(video, cores);
    let on_gpus = (1..)
        .zip(hardware)
        .map(|(after, encoder)| (encoder, hardware.get(after..)));
    for (encoder, after) in on_gpus.chain([(&software, None)]) {
        if Instant::now() >= by() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let plug = feed.plug()?;
        match Encoding::begin(encoder.command(video, &plug), output, first, feed, by) {
            Ok(encoding) => {
                eprintln!("Recording {}x{} with {}.", video.width, video.height, encoder.name());
                return Ok((encoding, after.map(<[Encoder]>::to_vec)));
            }
            Err(error) => eprintln!("{} did not start: {error}", encoder.name()),
        }
    }
    Err(io::Error::other("No video encoder could start."))
}

/// Reads the mixed sound beside the picture, which is input zero. It is put
/// later by what the encoder puts before it, or the picture would be.
fn hear(command: &mut Command, plug: &Plug) {
    command
        .args(["-probesize", "32", "-analyzeduration", "0"])
        .args(["-f", "f32le", "-ar", &sound::RATE.to_string(), "-ac", "2"])
        .args(["-i", &plug.name(), "-map", "0:v", "-map", "1:a"])
        .args(["-af", &format!("asetpts=PTS+{}", sound::PRIMING)]);
    encode_sound(command);
}

fn encode_sound(command: &mut Command) {
    command.args(["-c:a", "aac", "-b:a", "192k"]);
}

fn quiet() -> Command {
    let mut command = Command::new(FFMPEG);
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    command
}

impl Encoder {
    fn name(&self) -> &'static str {
        match self {
            Self::Nvenc => "h264_nvenc",
            Self::Vaapi(_) => "h264_vaapi",
            Self::Software(_) => "libx264",
        }
    }

    fn command(&self, video: Size, plug: &Plug) -> Command {
        let mut command = quiet();
        if let Self::Vaapi(node) = self {
            command.arg("-vaapi_device").arg(node);
        }
        command
            .args(["-probesize", "32", "-analyzeduration", "0"])
            .args(["-f", "rawvideo", "-pixel_format", "nv12"])
            .args(["-video_size", &format!("{}x{}", video.width, video.height)])
            .args(["-framerate", &RATE.to_string(), "-i", "pipe:0"]);
        hear(&mut command, plug);
        match self {
            Self::Nvenc => command
                .args(["-vf", BT709, "-c:v", self.name()])
                .args(["-preset", "p4", "-rc", "vbr", "-cq", "23", "-b:v", "0"]),
            Self::Vaapi(_) => command
                .args(["-vf", &format!("{BT709},hwupload"), "-c:v", self.name()])
                .args(["-rc_mode", "CQP", "-qp", "23"]),
            Self::Software(preset) => command
                .args(["-vf", &format!("{BT709},format=yuv420p"), "-c:v", self.name()])
                .args(["-preset", preset, "-crf", "23", "-x264-params", "8x8dct=1"]),
        };
        command
            .args(["-profile:v", "high", "-bf", "0", "-g", &(RATE * 2).to_string()])
            .args(FRAGMENTS);
        command
    }
}

/// Pass on what an encoder complains of, and keep when it first did.
fn log(complaints: ChildStderr) -> io::Result<Arc<OnceLock<Instant>>> {
    let first = Arc::new(OnceLock::new());
    let noted = Arc::clone(&first);
    std::thread::Builder::new()
        .name("recorder-encoder-log".into())
        .spawn(move || {
            for line in BufReader::new(complaints).split(b'\n').map_while(Result::ok) {
                noted.get_or_init(Instant::now);
                eprintln!("ffmpeg: {}", String::from_utf8_lossy(&line).trim_end());
            }
        })?;
    Ok(first)
}

/// A running encoder. Dropped before [`Encoding::finish`], it is killed.
pub(crate) struct Encoding {
    child: Child,
    input: Option<ChildStdin>,
}

impl Encoding {
    /// Put H.264 that is already encoded into `output`, which is emptied first,
    /// beginning with its first picture.
    pub(crate) fn wrap(output: &File, first: &[u8], feed: &Feed, by: By<'_>) -> io::Result<Self> {
        let plug = feed.plug()?;
        let mut command = quiet();
        command.args(["-probesize", "32", "-analyzeduration", "0"]).args([
            "-f",
            "h264",
            "-framerate",
            &RATE.to_string(),
            "-i",
            "pipe:0",
        ]);
        hear(&mut command, &plug);
        command.args(["-c:v", "copy"]).args(FRAGMENTS);
        Self::begin(command, output, &[first, &PICTURE_END].concat(), feed, by)
    }

    /// Run `command`, which reads `first` and writes to `output`. It has begun
    /// once the head of the file is there.
    fn begin(mut command: Command, mut output: &File, first: &[u8], feed: &Feed, by: By<'_>) -> io::Result<Self> {
        output.set_len(0)?;
        output.rewind()?;
        let begin_by = Instant::now() + START_TIMEOUT;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(output.try_clone()?)
            .stderr(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        let complaints = child.stderr.take();
        let mut encoding = Self { child, input };
        let complained = complaints.map(log).transpose()?.unwrap_or_default();
        encoding.prepare()?;
        let given_up = || {
            let usual = begin_by.min(by());
            complained
                .get()
                .map_or(usual, |complained| usual.min(*complained + COMPLAINT_TIMEOUT))
        };
        encoding.write_by(first, |_| given_up())?;
        while output.metadata()?.len() == 0 {
            if encoding.child.try_wait()?.is_some() {
                return Err(io::Error::other("it ended at once"));
            }
            if Instant::now() >= given_up() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "it did not begin"));
            }
            feed.pump()?;
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(encoding)
    }

    fn prepare(&self) -> io::Result<()> {
        if let Some(input) = &self.input {
            rustix::io::ioctl_fionbio(input, true)?;
            let _ = rustix::pipe::fcntl_setpipe_size(input, PIPE_BYTES);
        }
        Ok(())
    }

    /// Write one frame until `by`, unless the encoder takes nothing for too
    /// long before that.
    pub(crate) fn write(&mut self, frame: &[u8], by: By<'_>) -> io::Result<()> {
        self.write_by(frame, |progress| by().min(progress + STALL_TIMEOUT))
    }

    /// Write `bytes`, giving up at the moment `by` says from when the encoder
    /// last took some.
    fn write_by(&mut self, mut bytes: &[u8], by: impl Fn(Instant) -> Instant) -> io::Result<()> {
        let input = self
            .input
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        let mut progress = Instant::now();
        while !bytes.is_empty() {
            match input.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(taken) => {
                    bytes = &bytes[taken..];
                    progress = Instant::now();
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let left = by(progress).saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "The encoder stopped taking frames.",
                        ));
                    }
                    let mut fds = [PollFd::from_borrowed_fd(input.as_fd(), PollFlags::OUT)];
                    let left = Timespec::try_from(left.min(WAIT_SLICE)).map_err(io::Error::other)?;
                    match poll(&mut fds, Some(&left)) {
                        Ok(_) | Err(Errno::INTR) => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Let the encoder write what it holds, and wait for its end until `by`.
    pub(crate) fn finish(mut self, by: By<'_>) -> io::Result<()> {
        self.input = None;
        wait(&mut self.child, by)
    }
}

impl Drop for Encoding {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait(child: &mut Child, by: By<'_>) -> io::Result<()> {
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("FFmpeg failed: {status}")))
            };
        }
        if Instant::now() >= by() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "FFmpeg took too long."));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What becomes of a recording's sound once it is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finish {
    /// It is made evenly loud, and never clips.
    Even,
    /// It is copied.
    Keep,
    /// Nothing was ever listened to, so there is none.
    Silent,
}

/// How a recording is rewritten.
#[derive(Clone, Copy)]
pub(crate) struct Rewrite<'a> {
    pub finish: Finish,
    /// How long its picture is, where that is known. Sound past it is left out:
    /// it was written before the last frames were given up.
    pub length: Option<Duration>,
    pub by: By<'a>,
}

/// Copy a fragmented recording into an ordinary MP4 with its index first. The
/// picture is not encoded again.
pub(crate) fn rewrite(from: File, to: &File, how: Rewrite<'_>) -> io::Result<()> {
    let Rewrite { finish, length, by } = how;
    let mut command = quiet();
    command.args(["-i", "file:/proc/self/fd/0", "-map", "0:v", "-c:v", "copy"]);
    match finish {
        Finish::Even => {
            command.args(["-map", "0:a?", "-af", EVEN]);
            encode_sound(&mut command);
        }
        Finish::Keep => {
            command.args(["-map", "0:a?", "-c:a", "copy"]);
        }
        Finish::Silent => {}
    }
    if let Some(length) = length {
        let half_a_frame = Duration::from_secs(1) / (2 * RATE);
        command.args(["-t", &format!("{:.6}", (length + half_a_frame).as_secs_f64())]);
    }
    let mut child = command
        .args(["-movflags", "+faststart", "-f", "mp4", "file:/proc/self/fd/1"])
        .stdin(from)
        .stdout(to.try_clone()?)
        .spawn()?;
    wait(&mut child, by)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cpu_encodes_faster_when_there_is_more_to_do_or_less_to_do_it_with() {
        let small = Size {
            width: 1920,
            height: 1080,
        };
        for (video, cores, preset) in [
            (small, 16, "veryfast"),
            (small, 4, "ultrafast"),
            (crate::picture::LARGEST, 16, "ultrafast"),
        ] {
            assert_eq!(software(video, cores), Encoder::Software(preset));
        }
    }
    #[test]
    fn a_write_ends_at_its_limit_though_the_encoder_stopped_in_the_middle_of_a_frame() {
        let output = tempfile::tempfile().unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "printf head; head -c 3000000 > /dev/null; exec sleep 60"]);
        let far = Instant::now() + Duration::from_secs(60);
        let mut encoding = Encoding::begin(command, &output, b"first", &Feed::default(), &|| far).unwrap();
        let ended_from = Instant::now() + Duration::from_millis(300);
        let by = || {
            if Instant::now() < ended_from {
                far
            } else {
                ended_from + Duration::from_millis(200)
            }
        };
        let began = Instant::now();
        assert!(encoding.write(&vec![0; 8 << 20], &by).is_err());
        assert!(
            (300..8_000).contains(&began.elapsed().as_millis()),
            "{:?}",
            began.elapsed()
        );
    }
    #[test]
    fn no_encoder_is_started_once_the_time_is_over() {
        let output = tempfile::tempfile().unwrap();
        let video = Size { width: 2, height: 2 };
        let over = Instant::now();
        let Err(error) = start(video, &output, &[0; 6], &Feed::default(), &[Encoder::Nvenc], &|| over) else {
            panic!("an encoder started");
        };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    /// The highest sample of a recording's sound from one second to another.
    fn loudest(file: &std::path::Path, from: &str, to: &str) -> f32 {
        let output = Command::new(FFMPEG)
            .args(["-v", "error", "-ss", from, "-to", to, "-i"])
            .arg(file)
            .args(["-map", "0:a", "-f", "f32le", "-"])
            .output()
            .unwrap();
        let samples = output.stdout.as_chunks::<4>().0.iter();
        samples
            .map(|sample| f32::from_le_bytes(*sample).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_finish_brings_quiet_and_loud_together_and_can_leave_or_drop_the_sound() {
        if !crate::tests::tools::installed(&["ffmpeg"]) {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let draft = folder.path().join("draft.mp4");
        let made = Command::new(FFMPEG)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=60:duration=16",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=if(lt(t\\,8)\\,0.06\\,0.6)*sin(2100*t):s=48000:d=16",
            ])
            .args(["-c:a", "aac", "-movflags", "+empty_moov+default_base_moof"])
            .arg(&draft)
            .status()
            .unwrap();
        assert!(made.success());
        let far = Instant::now() + Duration::from_secs(30);
        let finished = |finish| {
            let file = folder.path().join(format!("{finish:?}.mp4"));
            let to = File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&file)
                .unwrap();
            let how = Rewrite {
                finish,
                length: None,
                by: &|| far,
            };
            rewrite(File::open(&draft).unwrap(), &to, how).unwrap();
            (loudest(&file, "1", "4"), loudest(&file, "12", "15"))
        };
        let (quiet, loud) = finished(Finish::Even);
        assert!(quiet > 0.25 && (0.6..1.0).contains(&loud), "{quiet} {loud}");
        let (quiet, loud) = finished(Finish::Keep);
        assert!(quiet < 0.1 && loud < 0.7, "{quiet} {loud}");
        let (quiet, loud) = finished(Finish::Silent);
        assert!(quiet == 0.0 && loud == 0.0, "{quiet} {loud}");
    }

    #[test]
    fn sound_beside_a_silence_and_at_the_end_is_as_loud_as_the_rest() {
        if !crate::tests::tools::installed(&["ffmpeg"]) {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let (draft, file) = (folder.path().join("draft.mp4"), folder.path().join("file.mp4"));
        let made = Command::new(FFMPEG)
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=64x64:rate=60:duration=12")
            .args(["-f", "lavfi", "-i"])
            .arg("aevalsrc=if(between(t\\,4\\,8)\\,0\\,0.2)*sin(2100*t):s=48000:d=12")
            .args(["-c:a", "aac", "-b:a", "192k"])
            .args(["-movflags", "+empty_moov+default_base_moof"])
            .arg(&draft)
            .status()
            .unwrap();
        assert!(made.success());
        let to = File::create_new(&file).unwrap();
        let far = Instant::now() + Duration::from_secs(30);
        let how = Rewrite {
            finish: Finish::Even,
            length: None,
            by: &|| far,
        };
        rewrite(File::open(&draft).unwrap(), &to, how).unwrap();
        for (from, until) in [
            ("0.5", "1.5"),
            ("3", "3.8"),
            ("8.2", "9"),
            ("10", "11"),
            ("11.2", "11.9"),
        ] {
            let heard = loudest(&file, from, until);
            assert!((0.6..1.0).contains(&heard), "{heard} from {from} s");
        }
        assert!(loudest(&file, "5", "7") < 0.02);
    }

    #[test]
    fn sound_past_the_end_of_the_picture_is_left_out_and_every_frame_kept() {
        if !crate::tests::tools::installed(&["ffmpeg", "ffprobe"]) {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let draft = folder.path().join("draft.mp4");
        let made = Command::new(FFMPEG)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=60:duration=1",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=440:r=48000:d=2",
                "-af",
                "asetpts=PTS+1024",
                "-c:a",
                "aac",
                "-bf",
                "0",
            ])
            .args(["-movflags", "+empty_moov+default_base_moof"])
            .arg(&draft)
            .status()
            .unwrap();
        assert!(made.success());
        let far = Instant::now() + Duration::from_secs(30);
        for finish in [Finish::Even, Finish::Keep] {
            let file = folder.path().join(format!("{finish:?}.mp4"));
            let to = File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&file)
                .unwrap();
            let how = Rewrite {
                finish,
                length: Some(crate::pace::due_at(60)),
                by: &|| far,
            };
            rewrite(File::open(&draft).unwrap(), &to, how).unwrap();
            let said = |stream: &str, entry: &str| {
                let output = Command::new("ffprobe")
                    .args(["-v", "error", "-count_packets", "-select_streams", stream])
                    .args(["-show_entries", &format!("stream={entry}"), "-of", "csv=p=0"])
                    .arg(&file)
                    .output()
                    .unwrap();
                String::from_utf8(output.stdout).unwrap().trim().parse::<f64>().unwrap()
            };
            let (frames, sound) = (said("v", "nb_read_packets"), said("a", "duration"));
            assert!((frames - 60.0).abs() < 0.5, "{finish:?}: {frames} frames");
            assert!((0.95..1.06).contains(&sound), "{finish:?}: {sound} s of sound");
        }
    }
}
