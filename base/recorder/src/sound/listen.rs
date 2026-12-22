// SPDX-License-Identifier: MIT
//! One source of PipeWire's, heard through its own recording program as the
//! person. It takes a copy of the sound and changes no device and no stream.

use super::track::{Frame, RATE, Track};
use std::fmt;
use std::io::{self, Read};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const PW_RECORD: &str = "pw-record";
const FRAME_BYTES: usize = size_of::<Frame>();
/// Samples PipeWire hands over at a time, which is what it does by itself.
const CHUNK: &str = "1024";

/// A source that gave nothing for this long is not waited for.
const WAITED_FOR: Duration = Duration::from_secs(1);

/// Where sound is heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// What the default output plays, whichever output that becomes.
    Desktop,
    /// The microphone that is the default now, and no other after it.
    Microphone,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Desktop => "desktop sound",
            Self::Microphone => "the microphone",
        })
    }
}

impl Place {
    fn properties(self) -> &'static str {
        match self {
            Self::Desktop => {
                r#"{ node.name = "crowbar-recorder-desktop", media.name = "Screen recording", stream.capture.sink = true }"#
            }
            Self::Microphone => {
                r#"{ node.name = "crowbar-recorder-microphone", media.name = "Screen recording", node.dont-reconnect = true }"#
            }
        }
    }
}

struct Heard {
    track: Track,
    last: Option<Instant>,
}

/// A source that is being heard. It is let go of when this is dropped.
pub(super) struct Listener {
    child: Child,
    reader: Option<JoinHandle<()>>,
    heard: Arc<Mutex<Heard>>,
    since: Instant,
}

fn lock(heard: &Mutex<Heard>) -> MutexGuard<'_, Heard> {
    heard.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(mut sound: ChildStdout, heard: &Mutex<Heard>) {
    let mut bytes = [0; 64 * FRAME_BYTES * 32];
    let mut held = 0;
    loop {
        match sound.read(&mut bytes[held..]) {
            Ok(0) => return,
            Ok(count) => {
                let now = Instant::now();
                held += count;
                let whole = held - held % FRAME_BYTES;
                let frames = bytes[..whole].as_chunks::<FRAME_BYTES>().0.iter().map(|frame| {
                    let [a, b, c, d, e, f, g, h] = *frame;
                    [[a, b, c, d], [e, f, g, h]].map(|sample| {
                        let sample = f32::from_le_bytes(sample);
                        if sample.is_finite() { sample } else { 0.0 }
                    })
                });
                let mut heard = lock(heard);
                heard.track.push(frames, now);
                heard.last = Some(now);
                drop(heard);
                bytes.copy_within(whole..held, 0);
                held -= whole;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

impl Listener {
    /// Listen at `place`, passing on what the program says if `aloud`.
    pub(super) fn start(place: Place, aloud: bool) -> io::Result<Self> {
        let mut child = Command::new(PW_RECORD)
            .args(["--raw", "--format", "f32", "--channels", "2"])
            .args(["--rate", &RATE.to_string(), "--latency", CHUNK])
            .args(["-P", place.properties(), "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(if aloud { Stdio::inherit() } else { Stdio::null() })
            .spawn()?;
        let heard = Arc::new(Mutex::new(Heard {
            track: Track::new(),
            last: None,
        }));
        let sound = child.stdout.take();
        let mut listener = Self {
            child,
            reader: None,
            heard: Arc::clone(&heard),
            since: Instant::now(),
        };
        let sound = sound.ok_or_else(|| io::Error::other("it has no output"))?;
        let reader = std::thread::Builder::new()
            .name("recorder-ear".into())
            .spawn(move || read(sound, &heard))?;
        listener.reader = Some(reader);
        Ok(listener)
    }

    pub(super) fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    pub(super) fn heard(&self) -> bool {
        lock(&self.heard).last.is_some()
    }

    /// How long it is since anything came.
    pub(super) fn quiet_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(lock(&self.heard).last.unwrap_or(self.since))
    }

    /// Until when what was heard has come, unless nothing came for a while.
    pub(super) fn reaches(&self, now: Instant) -> Option<Instant> {
        let heard = lock(&self.heard);
        heard
            .last
            .filter(|last| now.saturating_duration_since(*last) < WAITED_FOR)?;
        heard.track.reaches()
    }

    pub(super) fn mix_into(&self, out: &mut [Frame], upto: Instant) {
        lock(&self.heard).track.mix_into(out, upto);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
