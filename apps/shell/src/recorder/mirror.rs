// SPDX-License-Identifier: MIT
//! The connection that holds the camera, over which the person sees themselves. The recorder has
//! the camera open only as long as the shell holds one.

use std::{
    io::{BufReader, Read},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError},
};

use crowbar_ipc::line::{LineError, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{MAX_FRAME_SIDE, MAX_LINE, Refusal, Reply, Seen, Shown};

/// What the camera does, for whoever holds it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sight {
    /// It is about to be opened.
    Opening,
    /// A frame is there to be taken.
    Frame,
    /// It is closed until the recording goes on.
    Resting,
    /// It went away or never came, and is closed.
    Lost,
    /// It is closed for good. What refused it, or `None` where nothing did.
    Closed(Option<(Refusal, String)>),
}

/// A frame of the camera, mirrored: rows of blue, green, red and opaque.
pub(crate) struct Frame {
    pub(crate) side: u32,
    pub(crate) pixels: Vec<u8>,
}

#[derive(Default)]
struct Shared {
    /// The newest frame that nobody has taken.
    frame: Option<Frame>,
    stream: Option<UnixStream>,
    shown: Option<Shown>,
    over: bool,
}

/// Holds the camera until it is dropped.
pub(crate) struct Mirror {
    /// Which one this is, as its events say.
    pub(crate) turn: u64,
    shared: Arc<Mutex<Shared>>,
}

fn locked(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mirror {
    /// One that holds no camera.
    #[cfg(any(test, feature = "gallery"))]
    pub(super) fn blank(turn: u64) -> Self {
        Self {
            turn,
            shared: Arc::default(),
        }
    }

    /// `ask` connects and asks for the camera. `tell` hears what that does, and is false once
    /// nobody listens.
    pub(super) fn open(
        turn: u64,
        ask: impl FnOnce() -> Result<UnixStream, LineError> + Send + 'static,
        tell: impl Fn(Sight) -> bool + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let held = Arc::clone(&shared);
        std::thread::spawn(move || {
            let refused = watch(ask(), &held, &tell);
            tell(Sight::Closed(refused));
        });
        Self { turn, shared }
    }

    pub(crate) fn take_frame(&self) -> Option<Frame> {
        locked(&self.shared).frame.take()
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn give_frame(&self, frame: Frame) {
        locked(&self.shared).frame = Some(frame);
    }

    #[cfg(test)]
    pub(crate) fn shown(&self) -> Option<Shown> {
        locked(&self.shared).shown
    }

    /// Tells the recorder where the bubble is. Never waits for it.
    pub(crate) fn place(&self, shown: Shown) {
        let mut shared = locked(&self.shared);
        if shared.shown.replace(shown) == Some(shown) {
            return;
        }
        if let Some(mut stream) = shared.stream.as_ref()
            && let Err(error) = write_json_line(&mut stream, &shown)
        {
            log::warn!("Recorder: placing the camera: {error}");
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        let mut shared = locked(&self.shared);
        shared.over = true;
        if let Some(stream) = &shared.stream {
            let _ = stream.shutdown(Shutdown::Write);
        }
    }
}

/// Passes on what the recorder says until it hangs up, which is once the camera is let go of.
fn watch(
    asked: Result<UnixStream, LineError>,
    shared: &Mutex<Shared>,
    tell: &impl Fn(Sight) -> bool,
) -> Option<(Refusal, String)> {
    let gone = |error: &dyn std::fmt::Display| {
        log::warn!("Recorder: the camera: {error}");
        Some((
            Refusal::Unavailable,
            "The camera could not be shown. Try again.".to_owned(),
        ))
    };
    let stream = match asked {
        Ok(stream) => stream,
        Err(error) => return gone(&error),
    };
    let mut reader = match stream.try_clone() {
        Ok(stream) => BufReader::new(stream),
        Err(error) => return gone(&error),
    };
    let reply = read_buffered_bounded_bytes(&mut reader, MAX_LINE, false)
        .ok()
        .and_then(|line| serde_json::from_slice(&line).ok());
    match reply {
        Some(Reply::Changed) => {}
        Some(Reply::Refused { refusal, message }) => return Some((refusal, message)),
        other => return gone(&format_args!("{other:?}")),
    }
    {
        let mut shared = locked(shared);
        if shared.over {
            let _ = stream.shutdown(Shutdown::Write);
        } else if let Some(shown) = shared.shown {
            let _ = write_json_line(&mut &stream, &shown);
        }
        shared.stream = Some(stream);
    }
    while let Ok(line) = read_buffered_bounded_bytes(&mut reader, MAX_LINE, false) {
        let sight = match serde_json::from_slice(&line) {
            Ok(Seen::Opening) => Sight::Opening,
            Ok(Seen::Resting) => Sight::Resting,
            Ok(Seen::Lost) => Sight::Lost,
            Ok(Seen::Frame { side }) if (1..=MAX_FRAME_SIDE).contains(&side) => {
                let mut pixels = vec![0; side as usize * side as usize * 4];
                if reader.read_exact(&mut pixels).is_err() {
                    break;
                }
                let waits = locked(shared).frame.replace(Frame { side, pixels }).is_some();
                if waits {
                    continue;
                }
                Sight::Frame
            }
            other => {
                log::warn!("Recorder: the camera said {other:?}");
                break;
            }
        };
        if !tell(sight) {
            break;
        }
    }
    let over = locked(shared).stream.take();
    if let Some(stream) = over {
        let _ = stream.shutdown(Shutdown::Both);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::Receiver;
    use crowbar_ipc::line::read_bounded_line;
    use crowbar_protocol::recorder::Bubble;
    use std::{io::Write, time::Duration};

    const SHOWN: Shown = Shown {
        bubble: Bubble {
            x: 1,
            y: 2,
            side: 3,
            of: [4, 5],
        },
        pixels: 2,
    };

    /// A mirror, the recorder's end of its connection, and what it tells.
    fn opened() -> (Mirror, UnixStream, Receiver<Sight>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let (told, heard) = crate::channel::channel();
        let mirror = Mirror::open(3, move || Ok(ours), move |sight| told.send(sight).is_ok());
        (mirror, theirs, heard)
    }

    fn say(stream: &mut UnixStream, message: &impl serde::Serialize) {
        writeln!(stream, "{}", serde_json::to_string(message).unwrap()).unwrap();
    }

    fn read<T: serde::de::DeserializeOwned>(stream: &UnixStream) -> T {
        serde_json::from_str(&read_bounded_line(stream, MAX_LINE).unwrap()).unwrap()
    }

    #[test]
    fn a_mirror_shows_the_newest_frame_and_hangs_up_when_it_is_dropped() {
        let (mirror, mut stream, heard) = opened();
        say(&mut stream, &Reply::Changed);
        for shade in [1, 2] {
            say(&mut stream, &Seen::Frame { side: 2 });
            stream.write_all(&[shade; 16]).unwrap();
        }
        say(&mut stream, &Seen::Resting);
        let told = Ok;
        assert_eq!(heard.recv_blocking(), told(Sight::Frame));
        assert_eq!(
            heard.recv_blocking(),
            told(Sight::Resting),
            "a frame that waits is told once"
        );
        assert_eq!(mirror.take_frame().map(|frame| frame.pixels), Some(vec![2; 16]));
        assert!(mirror.take_frame().is_none());
        let moved = Shown { pixels: 9, ..SHOWN };
        mirror.place(moved);
        mirror.place(moved);
        assert_eq!(read::<Shown>(&stream), moved);
        drop(mirror);
        assert_eq!(
            stream.read(&mut [0; 8]).unwrap(),
            0,
            "it is told once more or stays connected"
        );
        assert!(heard.try_recv().is_err(), "it is closed before the recorder says so");
        drop(stream);
        assert_eq!(heard.recv_blocking(), told(Sight::Closed(None)));
    }

    #[test]
    fn a_mirror_dropped_before_it_is_answered_still_hangs_up() {
        let (mirror, mut stream, _heard) = opened();
        drop(mirror);
        say(&mut stream, &Reply::Changed);
        assert_eq!(stream.read(&mut [0; 8]).unwrap(), 0);
    }

    #[test]
    fn what_refuses_a_camera_is_told() {
        let (told, heard) = crate::channel::channel();
        let nobody = || Err(LineError::Connect(std::io::ErrorKind::NotFound.into()));
        let _mirror = Mirror::open(1, nobody, move |sight| told.send(sight).is_ok());
        assert!(matches!(
            heard.recv_blocking(),
            Ok(Sight::Closed(Some((Refusal::Unavailable, _))))
        ));
        let (_mirror, mut stream, heard) = opened();
        let why = (Refusal::NoTarget, "That camera is not there.".to_owned());
        say(
            &mut stream,
            &Reply::Refused {
                refusal: why.0,
                message: why.1.clone(),
            },
        );
        assert_eq!(heard.recv_blocking(), Ok(Sight::Closed(Some(why))));
    }
}
