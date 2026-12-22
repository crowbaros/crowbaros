// SPDX-License-Identifier: MIT
//! FFmpeg, which encodes raw frames and rewrites a finished recording. It is
//! handed open files and never the name of one.

use crate::pace::RATE;
use crate::picture::Size;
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
const PIPE_BYTES: usize = 1 << 20;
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
const PLAIN_PIXELS: u64 = 1920 * 1080;
const MANY_CORES: usize = 8;

/// An H.264 encoder to try.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Encoder {
    Nvenc,
    Vaapi(PathBuf),
    Software(&'static str),
}

/// The encoders to try for a video of this size, best first. The last one
/// needs no GPU.
fn encoders(video: Size) -> Vec<Encoder> {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let nvidia = Path::new("/dev/nvidiactl").exists();
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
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
    order(video, cores, nvidia, nodes)
}

fn order(video: Size, cores: usize, nvidia: bool, nodes: Vec<PathBuf>) -> Vec<Encoder> {
    let pixels = u64::from(video.width) * u64::from(video.height);
    let preset = if pixels <= PLAIN_PIXELS && cores >= MANY_CORES {
        "veryfast"
    } else {
        "ultrafast"
    };
    nvidia
        .then_some(Encoder::Nvenc)
        .into_iter()
        .chain(nodes.into_iter().map(Encoder::Vaapi))
        .chain([Encoder::Software(preset)])
        .collect()
}

/// Start the first encoder that takes the first frame, writing to `output`.
pub(crate) fn start(video: Size, output: &File, first: &[u8]) -> io::Result<Encoding> {
    for encoder in encoders(video) {
        match encoder.start(video, output, first) {
            Ok(encoding) => {
                eprintln!("Recording {}x{} with {}.", video.width, video.height, encoder.name());
                return Ok(encoding);
            }
            Err(error) => eprintln!("{} did not start: {error}", encoder.name()),
        }
    }
    Err(io::Error::other("No video encoder could start."))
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

    fn command(&self, video: Size) -> Command {
        let mut command = quiet();
        if let Self::Vaapi(node) = self {
            command.arg("-vaapi_device").arg(node);
        }
        command
            .args(["-probesize", "32", "-analyzeduration", "0"])
            .args(["-f", "rawvideo", "-pixel_format", "nv12"])
            .args(["-video_size", &format!("{}x{}", video.width, video.height)])
            .args(["-framerate", &RATE.to_string(), "-i", "pipe:0"]);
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

    /// Start encoding into `output`, which is emptied first, and hand over the
    /// first frame. It has started once it has written the head of the file.
    fn start(&self, video: Size, mut output: &File, first: &[u8]) -> io::Result<Encoding> {
        output.set_len(0)?;
        output.rewind()?;
        let by = Instant::now() + START_TIMEOUT;
        let mut child = self
            .command(video)
            .stdin(Stdio::piped())
            .stdout(output.try_clone()?)
            .stderr(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        let complained = child.stderr.take().map(log).transpose()?.unwrap_or_default();
        let mut encoding = Encoding { child, input };
        encoding.prepare()?;
        encoding.write_by(first, |_| by)?;
        while output.metadata()?.len() == 0 {
            if encoding.child.try_wait()?.is_some() {
                return Err(io::Error::other("it ended at once"));
            }
            if complained.get().is_some_and(|at| at.elapsed() >= COMPLAINT_TIMEOUT) {
                return Err(io::Error::other("it could not open"));
            }
            if Instant::now() >= by {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(encoding)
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
    /// Put H.264 that is already encoded into `output`, which is emptied first.
    pub(crate) fn wrap(mut output: &File) -> io::Result<Self> {
        output.set_len(0)?;
        output.rewind()?;
        let mut child = quiet()
            .args(["-probesize", "32", "-analyzeduration", "0"])
            .args(["-f", "h264", "-framerate", &RATE.to_string(), "-i", "pipe:0"])
            .args(["-c", "copy"])
            .args(FRAGMENTS)
            .stdin(Stdio::piped())
            .stdout(output.try_clone()?)
            .spawn()?;
        let input = child.stdin.take();
        let encoding = Self { child, input };
        encoding.prepare()?;
        Ok(encoding)
    }

    fn prepare(&self) -> io::Result<()> {
        if let Some(input) = &self.input {
            rustix::io::ioctl_fionbio(input, true)?;
            let _ = rustix::pipe::fcntl_setpipe_size(input, PIPE_BYTES);
        }
        Ok(())
    }

    /// Write one frame, unless the encoder takes nothing for too long.
    pub(crate) fn write(&mut self, frame: &[u8]) -> io::Result<()> {
        self.write_by(frame, |now| now + STALL_TIMEOUT)
    }

    fn write_by(&mut self, mut bytes: &[u8], by: impl Fn(Instant) -> Instant) -> io::Result<()> {
        let input = self
            .input
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        let mut limit = by(Instant::now());
        while !bytes.is_empty() {
            match input.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(taken) => {
                    bytes = &bytes[taken..];
                    limit = by(Instant::now());
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let left = limit.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "The encoder stopped taking frames.",
                        ));
                    }
                    let mut fds = [PollFd::from_borrowed_fd(input.as_fd(), PollFlags::OUT)];
                    let left = Timespec::try_from(left).map_err(io::Error::other)?;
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
    pub(crate) fn finish(mut self, by: Instant) -> io::Result<()> {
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

fn wait(child: &mut Child, by: Instant) -> io::Result<()> {
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("FFmpeg failed: {status}")))
            };
        }
        if Instant::now() >= by {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "FFmpeg took too long."));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Copy a fragmented recording into an ordinary MP4 with its index first,
/// encoding nothing again.
pub(crate) fn rewrite(from: File, to: &File, by: Instant) -> io::Result<()> {
    let mut child = quiet()
        .args(["-i", "file:/proc/self/fd/0", "-map", "0", "-c", "copy"])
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
    fn the_encoder_that_needs_no_gpu_is_always_last_and_is_faster_for_more_work() {
        let small = Size {
            width: 1920,
            height: 1080,
        };
        let node = PathBuf::from("/dev/dri/renderD128");
        for (video, cores, preset) in [
            (small, 16, "veryfast"),
            (small, 4, "ultrafast"),
            (crate::picture::LARGEST, 16, "ultrafast"),
        ] {
            let last = Encoder::Software(preset);
            assert_eq!(order(video, cores, false, Vec::new()), std::slice::from_ref(&last));
            assert_eq!(
                order(video, cores, true, vec![node.clone()]),
                [Encoder::Nvenc, Encoder::Vaapi(node.clone()), last]
            );
        }
    }
}
