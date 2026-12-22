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
const PW_METADATA: &str = "pw-metadata";
/// How long PipeWire has to say which microphone is the default.
const NAME_TIMEOUT: Duration = Duration::from_secs(2);
/// How long PipeWire may name no default before there is none. It names none
/// for a moment whenever it chooses its defaults again, as when a player starts.
const NO_DEFAULT_FOR: Duration = Duration::from_millis(500);
const ASK_AGAIN: Duration = Duration::from_millis(20);
const FRAME_BYTES: usize = size_of::<Frame>();
/// Samples PipeWire hands over at a time, which is what it does by itself.
const CHUNK: &str = "1024";

/// A source that gave nothing for this long is not waited for.
const WAITED_FOR: Duration = Duration::from_secs(1);

/// Where sound is heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place<'a> {
    /// What the default output plays, whichever output that becomes.
    Desktop,
    /// The microphone PipeWire calls by this name, and no other.
    Microphone(&'a str),
}

/// The name in what `pw-metadata` prints of a default.
fn named(said: &str) -> Option<String> {
    let (_, value) = said.split_once("value:'")?;
    let (value, _) = value.rsplit_once("' type:")?;
    let value: serde_json::Value = serde_json::from_str(value).ok()?;
    let name = value.get("name")?.as_str()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// The name of the microphone that is the default now, if there is one.
pub(crate) fn default_microphone() -> Option<String> {
    let by = Instant::now() + NO_DEFAULT_FOR;
    loop {
        let name = named_default();
        if name.is_some() || Instant::now() >= by {
            return name;
        }
        std::thread::sleep(ASK_AGAIN);
    }
}

/// The default microphone PipeWire names when it is asked once.
fn named_default() -> Option<String> {
    let mut child = Command::new(PW_METADATA)
        .args(["-n", "default", "0", "default.audio.source"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let by = Instant::now() + NAME_TIMEOUT;
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= by {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut said = String::new();
    child.stdout.take()?.read_to_string(&mut said).ok()?;
    named(&said)
}

impl fmt::Display for Place<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Desktop => "desktop sound",
            Self::Microphone(_) => "the microphone",
        })
    }
}

impl Place<'_> {
    fn properties(self) -> &'static str {
        match self {
            Self::Desktop => {
                r#"{ node.name = "crowbar-recorder-desktop", media.name = "Screen recording", stream.capture.sink = true }"#
            }
            Self::Microphone(_) => {
                r#"{ node.name = "crowbar-recorder-microphone", media.name = "Screen recording", node.dont-reconnect = true, node.dont-fallback = true, node.dont-move = true }"#
            }
        }
    }
}

pub(super) struct Heard {
    track: Track,
    last: Option<Instant>,
}

/// What a source gave until it was let go of.
pub(super) struct Tail(Arc<Mutex<Heard>>);

impl Tail {
    #[cfg(test)]
    pub(super) fn counting(origin: Instant) -> Self {
        let mut track = Track::new();
        for part in 1..=39_u32 {
            let from = (part - 1) * RATE / 10;
            let frames = (0..RATE / 10).map(|index| [(from + index) as f32 / RATE as f32 / 10.0; 2]);
            track.push(frames, origin + Duration::from_millis(100) * part);
        }
        Self(Arc::new(Mutex::new(Heard { track, last: None })))
    }

    pub(super) fn mix_into(&self, out: &mut [Frame], upto: Instant) {
        lock(&self.0).track.mix_into(out, upto);
    }

    /// Whether it has sound from after `upto`.
    pub(super) fn goes_past(&self, upto: Instant) -> bool {
        lock(&self.0).track.reaches().is_some_and(|end| end > upto)
    }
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
    /// Listen at `place`, passing on what the program says if `aloud`. It ends
    /// with the thread that starts it, also when the recorder is killed.
    pub(super) fn start(place: Place<'_>, aloud: bool) -> io::Result<Self> {
        let mut command = Command::new("setpriv");
        command.args(["--pdeathsig", "KILL", PW_RECORD]);
        if let Place::Microphone(name) = place {
            command.args(["--target", name]);
        }
        let mut child = command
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

    /// Let go of the source. It is not held once this returns. What it gave is
    /// kept to be mixed.
    pub(super) fn release(self) -> Tail {
        Tail(Arc::clone(&self.heard))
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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn the_default_is_read_whatever_it_is_called(name in "[ -~äß]{1,40}") {
            let value = serde_json::json!({ "name": name });
            let said = format!(
                "Found \"default\" metadata 43\nupdate: id:0 key:'default.audio.source' value:'{value}' type:'Spa:String:JSON'\n"
            );
            prop_assert_eq!(named(&said), Some(name));
        }

        #[test]
        fn anything_else_names_none(said in "[ -~]{0,80}") {
            prop_assume!(!said.contains("value:'"));
            prop_assert_eq!(named(&said), None);
        }
    }

    #[test]
    fn no_default_names_none() {
        for said in [
            "Found \"default\" metadata 39\n",
            "value:'{\"name\":\"\"}' type:'x'",
            "value:'null' type:'x'",
        ] {
            assert_eq!(named(said), None);
        }
    }
}
