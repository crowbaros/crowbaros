// SPDX-License-Identifier: MIT
//! A recording's sound: what the desktop plays and what the microphone hears,
//! mixed into one track that keeps step with the picture.

mod feed;
mod listen;
mod mix;
mod track;

pub(crate) use feed::{Feed, Plug};
pub(crate) use mix::{PRIMING, play};
pub(crate) use track::{Frame, RATE};

use crowbar_protocol::recorder::Source;
use listen::{Listener, Place};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a source that is listened to may give nothing before it is lost. A
/// headset takes a few seconds to turn its microphone on.
const SILENT_FOR: Duration = Duration::from_secs(5);
/// How often desktop sound that is lost is looked for.
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// The sources the person wants in the recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub desktop: bool,
    /// Which time it was turned on, or nothing while it is off. A microphone
    /// that is lost stays so until it is turned on again.
    pub microphone: Option<u32>,
}

/// How each source fares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sources {
    pub desktop: Source,
    pub microphone: Source,
    /// Which time the microphone was turned on that this is of.
    pub turn: Option<u32>,
}

#[derive(Default)]
struct Ear {
    listener: Option<Listener>,
    lost: bool,
    retry_at: Option<Instant>,
}

impl Ear {
    fn state(&self, wanted: bool) -> Source {
        match (wanted, self.lost) {
            (false, _) => Source::Off,
            (true, false) => Source::On,
            (true, true) => Source::Lost,
        }
    }

    fn lose(&mut self, now: Instant) {
        self.listener = None;
        self.lost = true;
        self.retry_at = Some(now + RETRY_INTERVAL);
    }

    fn listen(&mut self, place: Place, now: Instant) {
        match Listener::start(place, !self.lost) {
            Ok(listener) => self.listener = Some(listener),
            Err(error) => {
                if !self.lost {
                    eprintln!("Could not listen to {place}: {error}");
                }
                self.lose(now);
            }
        }
    }
}

#[derive(Default)]
struct Ears {
    desktop: Ear,
    microphone: Ear,
    /// The time the microphone was turned on that its state is of.
    turn: Option<u32>,
}

/// The sources of one recording. Dropped, or told to rest, it lets go of each.
#[derive(Default)]
pub(crate) struct Sound {
    ears: Mutex<Ears>,
    used: AtomicBool,
}

impl Sound {
    fn lock(&self) -> MutexGuard<'_, Ears> {
        self.ears.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether any source was ever wanted.
    pub(crate) fn used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }

    /// Let go of every source. None is held once this returns.
    pub(crate) fn rest(&self) {
        let mut ears = self.lock();
        ears.desktop.listener = None;
        ears.microphone.listener = None;
    }

    /// Hold the sources that are wanted, none of them while `paused`, and say
    /// how each fares. Whatever is not to be held is let go of before this
    /// returns.
    pub(crate) fn tend(&self, wanted: Wanted, paused: bool, now: Instant) -> Sources {
        let mut ears = self.lock();
        let Ears {
            desktop,
            microphone,
            turn,
        } = &mut *ears;
        if wanted != Wanted::default() {
            self.used.store(true, Ordering::Relaxed);
        }
        if *turn != wanted.microphone {
            *turn = wanted.microphone;
            *microphone = Ear::default();
        }
        if paused || !wanted.desktop {
            desktop.listener = None;
        }
        if paused {
            microphone.listener = None;
        }
        if !paused && wanted.desktop {
            if desktop.listener.is_none() && desktop.retry_at.is_none_or(|at| now >= at) {
                desktop.listen(Place::Desktop, now);
            }
            if let Some(listener) = &mut desktop.listener {
                if listener.ended() {
                    desktop.lose(now);
                } else {
                    desktop.lost = listener.quiet_for(now) > SILENT_FOR || desktop.lost && !listener.heard();
                }
            }
        }
        if !paused && wanted.microphone.is_some() && !microphone.lost {
            if microphone.listener.is_none() {
                microphone.listen(Place::Microphone, now);
            }
            if let Some(listener) = &mut microphone.listener
                && (listener.ended() || listener.quiet_for(now) > SILENT_FOR)
            {
                microphone.lose(now);
            }
        }
        Sources {
            desktop: desktop.state(wanted.desktop),
            microphone: microphone.state(wanted.microphone.is_some()),
            turn: wanted.microphone,
        }
    }

    /// Until when every source that gives sound has given it.
    fn reaches(&self, now: Instant) -> Option<Instant> {
        let ears = self.lock();
        [&ears.desktop, &ears.microphone]
            .into_iter()
            .filter_map(|ear| ear.listener.as_ref()?.reaches(now))
            .min()
    }

    /// Add to `out` what the sources heard in the time that ends at `upto`.
    fn mix_into(&self, out: &mut [Frame], upto: Instant) {
        let ears = self.lock();
        for listener in [&ears.desktop, &ears.microphone]
            .into_iter()
            .filter_map(|ear| ear.listener.as_ref())
        {
            listener.mix_into(out, upto);
        }
    }
}
