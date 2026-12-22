// SPDX-License-Identifier: MIT
//! The connection that holds the camera, over which the person sees themselves. The recorder has
//! the camera open only as long as the shell holds one.

use std::{
    io::{BufReader, Read},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use crowbar_ipc::line::{LineError, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{MAX_FRAME_SIDE, MAX_LINE, Refusal, Reply, Seen, Shown, Told};

/// How long the shell may show no frame before no more is read. The recorder closes a camera
/// whose frames nobody reads.
const UNSHOWN: Duration = Duration::from_secs(1);

/// What the camera does, for whoever holds it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sight {
    /// It is opened once [`Mirror::signed`] says that the sign is up for this opening.
    Opening(u64),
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
struct Link {
    shared: Mutex<Shared>,
    /// Told when a frame was shown, and when the mirror is dropped.
    changed: Condvar,
}

#[derive(Default)]
struct Shared {
    /// The newest frame that nobody has taken.
    frame: Option<Frame>,
    /// Since when one was not shown.
    waits: Option<Instant>,
    stream: Option<UnixStream>,
    shown: Option<Shown>,
    /// The opening the sign was last drawn for.
    signed: Option<u64>,
    over: bool,
}

/// Holds the camera until it is dropped.
pub(crate) struct Mirror {
    /// Which one this is, as its events say.
    pub(crate) turn: u64,
    link: Arc<Link>,
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says that no frame is left to be shown: they were, or what showed them is gone.
    fn expect_none(&self) {
        self.lock().waits = None;
        self.changed.notify_all();
    }

    /// Waits while the shell leaves a frame unshown for too long.
    fn wait_until_shown(&self) {
        let held_up =
            |shared: &mut Shared| !shared.over && shared.waits.is_some_and(|since| since.elapsed() >= UNSHOWN);
        drop(
            self.changed
                .wait_while(self.lock(), held_up)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

impl Mirror {
    /// One that holds no camera.
    #[cfg(any(test, feature = "gallery"))]
    pub(super) fn blank(turn: u64) -> Self {
        Self {
            turn,
            link: Arc::default(),
        }
    }

    /// `ask` connects and asks for the camera. `tell` hears what that does, and is false once
    /// nobody listens.
    pub(super) fn open(
        turn: u64,
        ask: impl FnOnce() -> Result<UnixStream, LineError> + Send + 'static,
        tell: impl Fn(Sight) -> bool + Send + 'static,
    ) -> Self {
        let link = Arc::<Link>::default();
        let held = Arc::clone(&link);
        std::thread::spawn(move || {
            let refused = watch(ask(), &held, &tell);
            tell(Sight::Closed(refused));
        });
        Self { turn, link }
    }

    pub(crate) fn take_frame(&self) -> Option<Frame> {
        self.link.lock().frame.take()
    }

    /// Says that the frames taken so far were shown, or that nothing is to show them.
    pub(crate) fn seen(&self) {
        self.link.expect_none();
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn give_frame(&self, frame: Frame) {
        let mut shared = self.link.lock();
        shared.frame = Some(frame);
        shared.waits.get_or_insert_with(Instant::now);
    }

    /// Whether a frame waits to be shown.
    #[cfg(test)]
    pub(crate) fn has_unseen(&self) -> bool {
        self.link.lock().waits.is_some()
    }

    #[cfg(test)]
    pub(crate) fn shown(&self) -> Option<Shown> {
        self.link.lock().shown
    }

    /// Tells the recorder where the bubble is. Never waits for it.
    pub(crate) fn place(&self, shown: Shown) {
        let mut shared = self.link.lock();
        if shared.shown.replace(shown) != Some(shown) {
            shared.tell(Told::Shows(shown));
        }
    }

    /// Tells the recorder that the sign is drawn for an opening, which it waits for.
    pub(crate) fn signed(&self, opening: u64) {
        let mut shared = self.link.lock();
        shared.signed = Some(opening);
        shared.tell(Told::Signed { opening });
    }

    #[cfg(test)]
    pub(crate) fn last_signed(&self) -> Option<u64> {
        self.link.lock().signed
    }
}

impl Shared {
    fn tell(&self, told: Told) {
        if let Some(mut stream) = self.stream.as_ref()
            && let Err(error) = write_json_line(&mut stream, &told)
        {
            log::warn!("Recorder: telling of the camera: {error}");
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        let mut shared = self.link.lock();
        shared.over = true;
        self.link.changed.notify_all();
        if let Some(stream) = &shared.stream {
            let _ = stream.shutdown(Shutdown::Write);
        }
    }
}

/// Passes on what the recorder says until it hangs up, which is once the camera is let go of.
fn watch(
    asked: Result<UnixStream, LineError>,
    link: &Link,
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
        let mut shared = link.lock();
        if shared.over {
            let _ = stream.shutdown(Shutdown::Write);
        } else if let Some(shown) = shared.shown {
            let _ = write_json_line(&mut &stream, &Told::Shows(shown));
        }
        shared.stream = Some(stream);
    }
    loop {
        link.wait_until_shown();
        let Ok(line) = read_buffered_bounded_bytes(&mut reader, MAX_LINE, false) else {
            break;
        };
        let sight = match serde_json::from_slice(&line) {
            Ok(Seen::Opening { opening }) => Sight::Opening(opening),
            Ok(Seen::Resting) => Sight::Resting,
            Ok(Seen::Lost) => Sight::Lost,
            Ok(Seen::Frame { side }) if (1..=MAX_FRAME_SIDE).contains(&side) => {
                let mut pixels = vec![0; side as usize * side as usize * 4];
                if reader.read_exact(&mut pixels).is_err() {
                    break;
                }
                let mut shared = link.lock();
                shared.waits.get_or_insert_with(Instant::now);
                if shared.frame.replace(Frame { side, pixels }).is_some() {
                    continue;
                }
                Sight::Frame
            }
            other => {
                log::warn!("Recorder: the camera said {other:?}");
                break;
            }
        };
        if sight != Sight::Frame {
            link.expect_none();
        }
        if !tell(sight) {
            break;
        }
    }
    let over = link.lock().stream.take();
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

    #[test]
    fn a_shell_that_shows_nothing_more_reads_no_more_frames_until_it_does() {
        const SIDE: u32 = 200;
        let (mirror, mut stream, heard) = opened();
        stream.set_write_timeout(Some(UNSHOWN)).unwrap();
        say(&mut stream, &Reply::Changed);
        let pixels = vec![7; (SIDE * SIDE * 4) as usize];
        let give = |stream: &mut UnixStream| {
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&Seen::Frame { side: SIDE }).unwrap()
            )?;
            stream.write_all(&pixels)
        };
        for _ in 0..90 {
            give(&mut stream).unwrap();
            assert_eq!(heard.recv_blocking(), Ok(Sight::Frame));
            assert!(mirror.take_frame().is_some());
            mirror.seen();
        }
        let held_up = Instant::now();
        let stalled = (0..1000).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            mirror.take_frame();
            give(&mut stream).is_err()
        });
        assert!(stalled, "it is read by a shell that takes frames and shows none");
        assert!((1..8).contains(&held_up.elapsed().as_secs()), "{:?}", held_up.elapsed());
        drop(mirror);
        while heard.recv_blocking() != Ok(Sight::Closed(None)) {
            stream.shutdown(Shutdown::Write).unwrap();
        }
    }

    #[test]
    fn a_picture_that_a_pause_hid_before_it_was_shown_holds_up_none_after_it() {
        for ends in [Seen::Resting, Seen::Lost] {
            let (mirror, mut stream, heard) = opened();
            say(&mut stream, &Reply::Changed);
            let give = |stream: &mut UnixStream| {
                say(stream, &Seen::Frame { side: 2 });
                stream.write_all(&[7; 16]).unwrap();
            };
            give(&mut stream);
            assert_eq!(heard.recv_blocking(), Ok(Sight::Frame));
            assert!(mirror.take_frame().is_some());
            say(&mut stream, &ends);
            assert_ne!(heard.recv_blocking(), Ok(Sight::Frame));
            std::thread::sleep(UNSHOWN + Duration::from_millis(100));
            say(&mut stream, &Seen::Opening { opening: 2 });
            assert_eq!(heard.recv_blocking(), Ok(Sight::Opening(2)));
            give(&mut stream);
            let until = Instant::now() + Duration::from_secs(5);
            while heard.try_recv() != Ok(Sight::Frame) {
                assert!(Instant::now() < until, "nothing is read after {ends:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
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
        assert_eq!(read::<Told>(&stream), Told::Shows(moved));
        say(&mut stream, &Seen::Opening { opening: 5 });
        assert_eq!(heard.recv_blocking(), told(Sight::Opening(5)));
        mirror.signed(5);
        assert_eq!(read::<Told>(&stream), Told::Signed { opening: 5 });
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
