// SPDX-License-Identifier: MIT
//! One camera, read through an `ffmpeg` of its own as the person.

use crate::bubble::{FACE_BYTES, Face, SIDE};
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FFMPEG: &str = "ffmpeg";
/// How much of a frame may wait to be read. The kernel gives less where it
/// allows less.
const WAITING_BYTES: usize = 1 << 20;
/// Lines of what `ffmpeg` says that are passed on. A camera that gives broken
/// frames has one said of each.
const MOST_LINES: usize = 5;
/// How long the kernel has to take a camera from a program that was killed.
const REAP_TIMEOUT: Duration = Duration::from_secs(3);
/// Frames whose memory is used again.
const SPARE: usize = 3;

/// What a camera is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Compressed frames of 1280 by 720, which most cameras have at 30 a second.
    Compressed,
    /// Plain frames, which are few a second at that size. The kernel gives the
    /// nearest size a camera has.
    Plain,
}

impl Way {
    pub(super) fn next(self) -> Option<Self> {
        match self {
            Self::Compressed => Some(Self::Plain),
            Self::Plain => None,
        }
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Compressed => &["-input_format", "mjpeg", "-video_size", "1280x720"],
            Self::Plain => &["-video_size", "640x480"],
        }
    }
}

/// A camera that is open. The kernel closes it with the thread that opened it,
/// also when the recorder is killed.
pub(super) struct Eye {
    child: Child,
    said: Arc<Said>,
}

/// What `ffmpeg` said.
#[derive(Default)]
struct Said {
    busy: AtomicBool,
}

/// Takes what a camera gives, until it returns false.
pub(super) trait Takes: Send + Sync + 'static {
    /// The next frame. False ends the reading.
    fn frame(&self, face: Arc<Face>) -> bool;
    /// No more comes.
    fn over(&self);
}

fn read(mut pictures: UnixStream, takes: &impl Takes, log: JoinHandle<()>) {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let mut spare: Vec<Arc<Face>> = Vec::with_capacity(SPARE);
    loop {
        let serial = FRAMES.fetch_add(1, Ordering::Relaxed);
        let free = spare.iter_mut().position(|face| Arc::get_mut(face).is_some());
        let mut face = free.map_or_else(
            || {
                Arc::new(Face {
                    serial,
                    pixels: vec![0; FACE_BYTES],
                })
            },
            |free| spare.swap_remove(free),
        );
        let Some(fresh) = Arc::get_mut(&mut face) else { break };
        fresh.serial = serial;
        if pictures.read_exact(&mut fresh.pixels).is_err() {
            break;
        }
        if spare.len() < SPARE {
            spare.push(Arc::clone(&face));
        }
        if !takes.frame(face) {
            return;
        }
    }
    let _ = log.join();
    takes.over();
}

fn log(complaints: ChildStderr, said: &Said) {
    let mut lines = 0;
    for line in BufReader::new(complaints).split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        if line.contains("Device or resource busy") {
            said.busy.store(true, Ordering::Relaxed);
        }
        lines += 1;
        if lines <= MOST_LINES {
            eprintln!("The camera's ffmpeg: {}", line.trim_end());
        }
    }
}

impl Eye {
    /// Open the camera at `node` and hand each frame to `takes`. The frames
    /// come over a socket, which no other program can open through `/proc` as it
    /// could a pipe.
    pub(super) fn open(node: &Path, way: Way, takes: impl Takes) -> io::Result<Self> {
        let shape = format!("crop='min(iw,ih)':'min(iw,ih)',scale={SIDE}:{SIDE}:flags=bilinear");
        let (pictures, theirs) = UnixStream::pair()?;
        let _ = rustix::net::sockopt::set_socket_send_buffer_size(&theirs, WAITING_BYTES);
        let mut child = Command::new("setpriv")
            .args(["--pdeathsig", "KILL", FFMPEG])
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(["-threads", "1", "-fflags", "nobuffer", "-f", "v4l2", "-framerate", "30"])
            .args(way.arguments())
            .arg("-i")
            .arg(node)
            .args(["-an", "-vf", &shape, "-pix_fmt", "bgra"])
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(OwnedFd::from(theirs))
            .stderr(Stdio::piped())
            .spawn()?;
        let said = Arc::new(Said::default());
        let complaints = child.stderr.take();
        let eye = Self {
            child,
            said: Arc::clone(&said),
        };
        let started = || -> io::Result<()> {
            let complaints = complaints.ok_or_else(|| io::Error::other("it says nothing"))?;
            let log = std::thread::Builder::new()
                .name("recorder-camera-log".into())
                .spawn(move || log(complaints, &said))?;
            std::thread::Builder::new()
                .name("recorder-eye".into())
                .spawn(move || read(pictures, &takes, log))?;
            Ok(())
        };
        match started() {
            Ok(()) => Ok(eye),
            Err(error) => {
                eye.shut(|| {});
                Err(error)
            }
        }
    }

    /// Whether another program has the camera.
    pub(super) fn is_busy(&self) -> bool {
        self.said.busy.load(Ordering::Relaxed)
    }

    /// Close the camera, and do `closed` once it is. It is once this returns,
    /// unless the kernel cannot get it back.
    pub(super) fn shut(mut self, closed: impl FnOnce() + Send + 'static) {
        let _ = self.child.kill();
        let by = Instant::now() + REAP_TIMEOUT;
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() >= by {
                eprintln!("The camera's driver does not let go of it.");
                let _ = std::thread::Builder::new()
                    .name("recorder-camera-reaper".into())
                    .spawn(move || {
                        let _ = self.child.wait();
                        closed();
                    });
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        closed();
    }
}
