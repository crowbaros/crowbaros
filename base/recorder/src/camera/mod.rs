// SPDX-License-Identifier: MIT
//! The person's camera. It is open only while the shell holds a connection
//! that shows them its picture, and only while a recording runs or is about to.

mod eye;
mod find;

#[cfg(test)]
pub(crate) use find::with_a_camera;
pub(crate) use find::{Chosen, Places};

use crate::bubble::{self, Face, SIDE, Worn};
use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{MAX_LINE, Seen, Shown, Source, Told};
use eye::{Eye, Takes, Way};
use std::cell::Cell;
use std::io::{self, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a camera may take to give its first frame.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(8);
/// How long one that gave frames may give none.
const SILENT_FOR: Duration = Duration::from_secs(3);
/// How long the shell may leave a frame untaken. It shows the person nothing
/// then.
const SHOW_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the shell has to draw the sign before a camera is opened.
const SIGN_TIMEOUT: Duration = Duration::from_secs(2);
/// How long letting go of a camera may take, a wait for another doing it
/// included.
const REST_TIMEOUT: Duration = Duration::from_secs(4);

/// Why a camera gives nothing more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loss {
    /// Another program has it.
    Busy,
    Gone,
}

/// What of the camera belongs in the frames being written.
pub(crate) enum Look {
    Nothing,
    /// The recording is paused or over, and the frames still owed are from
    /// before that.
    AsItWas,
    Bubble(Worn),
}

/// The camera a connection asked for.
struct Held {
    /// Which connection.
    turn: u64,
    chosen: Chosen,
    shown: Shown,
    way: Way,
    /// The opening the shell was told of, and until when it has to show the sign.
    announced: Option<(u64, Instant)>,
    /// The opening the shell last showed the sign for.
    signed: Option<u64>,
    lost: bool,
    /// Whether it gave a frame since it was opened last.
    gave: bool,
    /// Whether it ever gave one this way.
    works: bool,
    newest: Option<Arc<Face>>,
}

/// A camera that is open.
struct Opened {
    /// Which time a camera was opened.
    number: u64,
    /// The connection it was opened for.
    turn: u64,
    eye: Eye,
}

#[derive(Default)]
struct Inner {
    turns: u64,
    held: Option<Held>,
    /// Whether the camera may be open now.
    may: bool,
    eye: Option<Opened>,
    /// The connection of each camera that may be open, from before it is opened
    /// until it is closed.
    open: Vec<u64>,
    /// Which time a camera was opened. What an earlier one gives is dropped.
    openings: u64,
    /// How many openings the shell was told of.
    announcements: u64,
    /// Someone is opening or closing the camera and does not hold the lock.
    moving: bool,
    /// When the camera was opened or last gave a frame.
    heard_at: Option<Instant>,
    /// The camera ended by itself.
    over: bool,
}

/// The one camera that can be open, and who decides that it is.
#[derive(Default)]
pub(crate) struct Lens {
    inner: Mutex<Inner>,
    changed: Condvar,
}

/// A camera that somebody let go of and that may be open still.
#[must_use]
pub(crate) struct Left(u64);

/// What the thread of a connection does next.
enum Step {
    /// Say that the camera opens, for the shell to show the sign.
    Announce,
    Open(Chosen, Way),
    Lose(Loss),
    /// Open it another way.
    Again,
    Show(Arc<Face>, u32),
    Rest,
    End,
}

/// What one opening of a camera gives.
struct Opening {
    lens: Arc<Lens>,
    number: u64,
}

impl Takes for Opening {
    fn frame(&self, face: Arc<Face>) -> bool {
        let mut inner = self.lens.lock();
        if inner.openings != self.number {
            return false;
        }
        inner.heard_at = Some(Instant::now());
        if let Some(held) = &mut inner.held {
            (held.gave, held.works) = (true, true);
            held.newest = Some(face);
        }
        self.lens.changed.notify_all();
        true
    }

    fn over(&self) {
        let mut inner = self.lens.lock();
        if inner.openings == self.number {
            inner.over = true;
            self.lens.changed.notify_all();
        }
    }
}

impl Inner {
    fn holds(&self, turn: u64) -> Option<&Held> {
        self.held.as_ref().filter(|held| held.turn == turn)
    }

    /// What the connection `turn` does now, or until when it waits. `sent` is
    /// the frame the shell has.
    fn step(&self, turn: u64, sent: Option<u64>, resting: bool, now: Instant) -> Result<Step, Option<Instant>> {
        let Some(held) = self.holds(turn) else {
            return Ok(Step::End);
        };
        if held.lost {
            return Err(None);
        }
        if !self.may {
            return if resting || self.open.contains(&turn) {
                Err(None)
            } else {
                Ok(Step::Rest)
            };
        }
        if self.moving {
            return Err(None);
        }
        let Some(Opened { eye, .. }) = &self.eye else {
            return match held.announced {
                None => Ok(Step::Announce),
                Some((opening, _)) if held.signed == Some(opening) => Ok(Step::Open(held.chosen.clone(), held.way)),
                Some((_, by)) if now >= by => Ok(Step::Lose(Loss::Gone)),
                Some((_, by)) => Err(Some(by)),
            };
        };
        if self.over {
            return Ok(match held.way.next() {
                _ if eye.is_busy() => Step::Lose(Loss::Busy),
                Some(_) if !held.works => Step::Again,
                _ => Step::Lose(Loss::Gone),
            });
        }
        let patience = if held.gave { SILENT_FOR } else { FIRST_FRAME_TIMEOUT };
        let until = self.heard_at.map(|at| at + patience);
        if until.is_some_and(|until| now >= until) {
            return Ok(Step::Lose(Loss::Gone));
        }
        match &held.newest {
            Some(face) if sent != Some(face.serial) => {
                Ok(Step::Show(Arc::clone(face), held.shown.pixels.clamp(1, SIDE)))
            }
            _ => Err(until),
        }
    }
}

impl Lens {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until nobody is opening or closing the camera, until `by`.
    fn settled<'a>(&'a self, inner: MutexGuard<'a, Inner>, by: Instant) -> MutexGuard<'a, Inner> {
        let left = by.saturating_duration_since(Instant::now());
        self.changed
            .wait_timeout_while(inner, left, |inner| inner.moving)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Make a change after which the camera may not be open as it is, and let
    /// go of it. It is not open once this returns. A change that finds nothing
    /// to do returns false, and waits for whoever did it.
    fn let_go(self: &Arc<Self>, change: impl FnOnce(&mut Inner) -> bool) {
        let by = Instant::now() + REST_TIMEOUT;
        let mut inner = self.lock();
        if !change(&mut inner) {
            drop(self.settled(inner, by));
            return;
        }
        inner.openings += 1;
        self.changed.notify_all();
        let mut inner = self.settled(inner, by);
        let Some(Opened { turn, eye, .. }) = inner.eye.take() else {
            return;
        };
        inner.moving = true;
        drop(inner);
        self.shut(turn, eye);
        self.lock().moving = false;
        self.changed.notify_all();
    }

    /// Close the camera of a connection.
    fn shut(self: &Arc<Self>, turn: u64, eye: Eye) {
        let lens = Arc::clone(self);
        eye.shut(move || lens.closed(turn));
    }

    fn closed(&self, turn: u64) {
        let mut inner = self.lock();
        if let Some(at) = inner.open.iter().position(|open| *open == turn) {
            inner.open.swap_remove(at);
        }
        self.changed.notify_all();
    }

    /// Wait until no camera of a connection is open, however long its driver
    /// takes.
    fn wait_until_closed(&self, turn: u64) {
        drop(
            self.changed
                .wait_while(self.lock(), |inner| inner.open.contains(&turn))
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// Change what a connection holds and let go of the camera, if it still has
    /// it.
    fn let_go_for(self: &Arc<Self>, turn: u64, change: impl FnOnce(&mut Held)) {
        self.let_go(|inner| {
            let held = inner.held.as_mut().filter(|held| held.turn == turn);
            held.map(change).is_some()
        });
    }

    /// Let go of the camera until [`Lens::wake`].
    pub(crate) fn rest(self: &Arc<Self>) {
        self.let_go(|inner| {
            inner.may = false;
            if let Some(held) = &mut inner.held {
                held.newest = None;
            }
            true
        });
    }

    /// Let the camera be open from here on, if someone is shown it.
    pub(crate) fn wake(&self) {
        let mut inner = self.lock();
        if !std::mem::replace(&mut inner.may, true) {
            self.changed.notify_all();
        }
    }

    /// Give a connection the camera, in place of any other. It opens once it
    /// may.
    pub(crate) fn hold(self: &Arc<Self>, chosen: Chosen, shown: Shown) -> u64 {
        let (turn, left) = self.seat(chosen, shown);
        self.finish(&left);
        turn
    }

    /// Give a connection the camera as [`Lens::hold`] does, and wait for
    /// nothing. The camera of the one before is for [`Lens::finish`] to close.
    pub(crate) fn seat(&self, chosen: Chosen, shown: Shown) -> (u64, Left) {
        let mut inner = self.lock();
        inner.turns += 1;
        let turn = inner.turns;
        inner.held = Some(Held {
            turn,
            chosen,
            shown,
            way: Way::Compressed,
            announced: None,
            signed: None,
            lost: false,
            gave: false,
            works: false,
            newest: None,
        });
        inner.openings += 1;
        let left = Left(inner.openings);
        drop(inner);
        self.changed.notify_all();
        (turn, left)
    }

    /// Take the camera from whoever has it, until the next recording, and wait
    /// for nothing. It is for [`Lens::finish`] to close.
    pub(crate) fn leave(&self) -> Left {
        let mut inner = self.lock();
        inner.held = None;
        inner.may = false;
        inner.openings += 1;
        let left = Left(inner.openings);
        drop(inner);
        self.changed.notify_all();
        left
    }

    /// Close the camera that was left, or wait for whoever closes it. One that
    /// was opened since stays.
    pub(crate) fn finish(self: &Arc<Self>, left: &Left) {
        let mut inner = self.settled(self.lock(), Instant::now() + REST_TIMEOUT);
        let Some(Opened { turn, eye, .. }) = inner.eye.take_if(|opened| opened.number < left.0) else {
            return;
        };
        inner.moving = true;
        drop(inner);
        self.shut(turn, eye);
        self.lock().moving = false;
        self.changed.notify_all();
    }

    /// Take the camera from a connection.
    pub(crate) fn release(self: &Arc<Self>, turn: u64) {
        self.let_go(|inner| {
            let holds = inner.holds(turn).is_some();
            if holds {
                inner.held = None;
            }
            holds
        });
    }

    /// Take the camera from whoever has it, until the next recording.
    pub(crate) fn close(self: &Arc<Self>) {
        let left = self.leave();
        self.finish(&left);
    }

    pub(crate) fn state(&self) -> Source {
        match &self.lock().held {
            None => Source::Off,
            Some(held) if held.lost => Source::Lost,
            Some(_) => Source::On,
        }
    }

    pub(crate) fn look(&self) -> Look {
        let inner = self.lock();
        if !inner.may {
            return Look::AsItWas;
        }
        let worn = inner.held.as_ref().and_then(|held| {
            Some(Worn {
                face: Arc::clone(held.newest.as_ref()?),
                bubble: held.shown.bubble,
            })
        });
        worn.map_or(Look::Nothing, Look::Bubble)
    }

    fn open(self: &Arc<Self>, turn: u64, chosen: &Chosen, way: Way) {
        let Some(opening) = self.opening(turn) else { return };
        let number = opening.number;
        let opened = chosen
            .node()
            .ok_or_else(|| io::Error::other("it is not there"))
            .and_then(|node| Eye::open(&node, way, opening));
        self.opened(turn, number, opened);
    }

    /// Begin to open the camera for a connection, if it may be. What becomes of
    /// that is for [`Lens::opened`].
    fn opening(self: &Arc<Self>, turn: u64) -> Option<Opening> {
        let mut inner = self.lock();
        if inner.holds(turn).is_none() || !inner.may || inner.moving {
            return None;
        }
        inner.moving = true;
        inner.over = false;
        inner.open.push(turn);
        if let Some(held) = &mut inner.held {
            (held.gave, held.announced) = (false, None);
        }
        Some(Opening {
            lens: Arc::clone(self),
            number: inner.openings,
        })
    }

    fn opened(self: &Arc<Self>, turn: u64, number: u64, eye: io::Result<Eye>) {
        let mut inner = self.lock();
        let wanted = inner.openings == number;
        match eye {
            Ok(eye) if wanted => {
                inner.eye = Some(Opened { number, turn, eye });
                inner.heard_at = Some(Instant::now());
            }
            Ok(eye) => {
                drop(inner);
                self.shut(turn, eye);
                inner = self.lock();
            }
            Err(error) => {
                eprintln!("The camera could not be opened: {error}");
                if let Some(held) = inner.held.as_mut().filter(|_| wanted) {
                    held.lost = true;
                }
                drop(inner);
                self.closed(turn);
                inner = self.lock();
            }
        }
        inner.moving = false;
        drop(inner);
        self.changed.notify_all();
    }

    fn next(&self, turn: u64, sent: Option<u64>, resting: bool) -> Step {
        let mut inner = self.lock();
        loop {
            let now = Instant::now();
            let until = match inner.step(turn, sent, resting, now) {
                Ok(Step::Rest) => {
                    if let Some(held) = &mut inner.held {
                        held.announced = None;
                    }
                    return Step::Rest;
                }
                Ok(step) => return step,
                Err(until) => until,
            };
            inner = match until {
                None => self.changed.wait(inner).unwrap_or_else(PoisonError::into_inner),
                Some(until) => {
                    self.changed
                        .wait_timeout(inner, until - now)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
    }

    /// The opening to tell the shell of, or nothing once the connection lost the
    /// camera.
    fn announce(&self, turn: u64) -> Option<u64> {
        let mut inner = self.lock();
        inner.announcements += 1;
        let opening = inner.announcements;
        let held = inner.held.as_mut().filter(|held| held.turn == turn)?;
        held.announced = Some((opening, Instant::now() + SIGN_TIMEOUT));
        Some(opening)
    }

    /// Take in where the shell shows the bubble and that its sign is up, until
    /// it hangs up.
    fn follow(self: &Arc<Self>, turn: u64, stream: &UnixStream) {
        let mut lines = BufReader::new(stream);
        while let Ok(line) = read_buffered_bounded_bytes(&mut lines, MAX_LINE, false) {
            let Ok(told) = serde_json::from_slice::<Told>(&line) else {
                break;
            };
            if let Some(held) = self.lock().held.as_mut().filter(|held| held.turn == turn) {
                match told {
                    Told::Shows(shown) => held.shown = shown,
                    Told::Signed { opening } => held.signed = Some(opening),
                }
            }
            self.changed.notify_all();
        }
        self.release(turn);
    }

    /// Keep the camera open for a connection as long as both last, showing
    /// what it gives. `lost` is told once when it gives nothing more, or when the
    /// shell reads nothing more, which hears so once it reads again. It is closed
    /// once this returns.
    pub(crate) fn serve(self: &Arc<Self>, turn: u64, stream: &UnixStream, lost: impl Fn(Loss)) -> io::Result<()> {
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(Some(SHOW_TIMEOUT))?;
        std::thread::scope(|scope| {
            let _over = Leaving {
                lens: self,
                turn,
                stream,
            };
            std::thread::Builder::new()
                .name("recorder-bubble".into())
                .spawn_scoped(scope, || self.follow(turn, stream))?;
            let (mut sent, mut resting, told) = (None, false, Cell::new(false));
            let tell = |seen: &Seen, pixels: &[u8]| {
                let mut words = serde_json::to_vec(seen).map_err(io::Error::other)?;
                words.push(b'\n');
                words.extend_from_slice(pixels);
                let rest = write_what_is_read(stream, &words)?;
                if rest.is_empty() {
                    return Ok(());
                }
                self.let_go_for(turn, |held| (held.lost, held.newest) = (true, None));
                if !told.replace(true) {
                    lost(Loss::Gone);
                }
                self.wait_until_closed(turn);
                stream.set_write_timeout(None)?;
                (&*stream).write_all(rest)?;
                write_json_line(&mut &*stream, &Seen::Lost).map_err(io::Error::other)
            };
            loop {
                match self.next(turn, sent, resting) {
                    Step::End => return Ok(()),
                    Step::Announce => {
                        if let Some(opening) = self.announce(turn) {
                            resting = false;
                            tell(&Seen::Opening { opening }, &[])?;
                        }
                    }
                    Step::Open(chosen, way) => {
                        self.open(turn, &chosen, way);
                        let missing = matches!(self.lock().holds(turn), Some(held) if held.lost);
                        if missing && !told.replace(true) {
                            lost(Loss::Gone);
                            tell(&Seen::Lost, &[])?;
                        }
                    }
                    Step::Again => self.let_go_for(turn, |held| held.way = held.way.next().unwrap_or(held.way)),
                    Step::Lose(loss) => {
                        self.let_go_for(turn, |held| (held.lost, held.newest) = (true, None));
                        if !told.replace(true) {
                            lost(loss);
                        }
                        self.wait_until_closed(turn);
                        tell(&Seen::Lost, &[])?;
                    }
                    Step::Rest => {
                        resting = true;
                        tell(&Seen::Resting, &[])?;
                    }
                    Step::Show(face, side) => {
                        sent = Some(face.serial);
                        let picture = bubble::scaled(&face.pixels, side, true);
                        tell(&Seen::Frame { side }, &picture)?;
                    }
                }
            }
        })
    }
}

/// Write until the shell reads nothing more for a while. Returns what is left
/// then, which has to come before anything else that is said.
fn write_what_is_read<'a>(mut stream: &UnixStream, mut words: &'a [u8]) -> io::Result<&'a [u8]> {
    while !words.is_empty() {
        match stream.write(words) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => words = &words[written..],
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(words)
}

/// Closes the camera and then hangs up, however serving it ends.
struct Leaving<'a> {
    lens: &'a Arc<Lens>,
    turn: u64,
    stream: &'a UnixStream,
}

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.lens.release(self.turn);
        self.lens.wait_until_closed(self.turn);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::recorder::Bubble;
    use std::path::Path;

    #[test]
    fn a_camera_that_fails_before_it_is_known_to_be_open_is_asked_for_the_other_way() {
        let folder = tempfile::tempdir().unwrap();
        let places = find::with_a_camera(folder.path());
        let id = places.cameras()[0].camera.id.clone();
        let of = [4, 4];
        let bubble = Bubble {
            x: 0,
            y: 0,
            side: 1,
            of,
        };
        let lens = Arc::new(Lens::default());
        let turn = lens.hold(places.camera(&id).unwrap(), Shown { bubble, pixels: 1 });
        lens.wake();
        assert!(matches!(
            lens.lock().step(turn, None, false, Instant::now()),
            Ok(Step::Announce)
        ));
        let opening = lens.opening(turn).unwrap();
        let number = opening.number;
        let eye = Eye::open(Path::new("/nonexistent/video0"), Way::Compressed, opening);
        let by = Instant::now() + Duration::from_secs(20);
        while !lens.lock().over {
            assert!(Instant::now() < by, "it does not fail");
            std::thread::sleep(Duration::from_millis(1));
        }
        lens.opened(turn, number, eye);
        assert!(matches!(
            lens.lock().step(turn, None, false, Instant::now()),
            Ok(Step::Again)
        ));
        lens.close();
        assert!(lens.lock().open.is_empty());
    }

    #[test]
    fn a_camera_that_was_left_is_closed_whoever_let_go_of_something_since() {
        let folder = tempfile::tempdir().unwrap();
        let places = find::with_a_camera(folder.path());
        let chosen = places.camera(&places.cameras()[0].camera.id).unwrap();
        let of = [4, 4];
        let bubble = Bubble {
            x: 0,
            y: 0,
            side: 1,
            of,
        };
        let lens = Arc::new(Lens::default());
        let turn = lens.hold(chosen, Shown { bubble, pixels: 1 });
        lens.wake();
        let opening = lens.opening(turn).unwrap();
        let number = opening.number;
        let eye = Eye::open(Path::new("/nonexistent/video0"), Way::Compressed, opening);
        lens.opened(turn, number, eye);
        let (first, second) = (lens.leave(), lens.leave());
        lens.finish(&first);
        assert!(lens.lock().open.is_empty(), "it is open once it was waited for");
        lens.finish(&second);
    }
}
