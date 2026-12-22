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

use crowbar_protocol::recorder::{Heard, Source};
use listen::{Listener, Place, Tail};
pub(crate) use listen::{default_microphone, named_microphones};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a source that is listened to may give nothing before it is lost. A
/// headset takes a few seconds to turn its microphone on.
const SILENT_FOR: Duration = Duration::from_secs(5);
/// The quietest sample anyone would hear: 60 dB below full scale.
const AUDIBLE: f32 = 0.001;
/// How often desktop sound that is lost is looked for.
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// The sources the person wants in the recording.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub desktop: bool,
    /// The microphone, or nothing while it is off.
    pub microphone: Option<Microphone>,
}

/// A microphone someone turned on. One that is lost stays so until it is
/// turned on again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Microphone {
    /// Which time it was turned on.
    pub turn: u32,
    /// The name of the one that was the default then, if there was one, or the
    /// serial of the one a thread's recording was allowed. The recording stays
    /// with it.
    pub name: Option<String>,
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
    /// What the listeners before gave, until the mix is past it.
    tails: Vec<Tail>,
    lost: bool,
    retry_at: Option<Instant>,
    /// The samples written while it was heard, and the loudest of them.
    heard: u64,
    loudest: f32,
}

impl Ear {
    /// Add to `out` what it heard in the time that ends at `upto`.
    fn mix_into(&mut self, out: &mut [Frame], upto: Instant) {
        let mut own = vec![Frame::default(); out.len()];
        let mut gives = false;
        for tail in &self.tails {
            gives |= tail.goes_past(upto);
            tail.mix_into(&mut own, upto);
        }
        self.tails.retain(|tail| tail.goes_past(upto));
        if let Some(listener) = &self.listener {
            gives |= listener.gives(upto);
            listener.mix_into(&mut own, upto);
        }
        if gives {
            self.heard += own.len() as u64;
        }
        for (out, own) in out.iter_mut().zip(own) {
            for (out, own) in out.iter_mut().zip(own) {
                self.loudest = self.loudest.max(own.abs());
                *out += own;
            }
        }
    }

    fn result(&self) -> Heard {
        Heard {
            heard_ms: self.heard * 1000 / u64::from(RATE),
            silent: self.loudest < AUDIBLE,
            lost: self.lost,
        }
    }

    fn state(&self, wanted: bool) -> Source {
        match (wanted, self.lost) {
            (false, _) => Source::Off,
            (true, false) => Source::On,
            (true, true) => Source::Lost,
        }
    }

    /// Let go of the source, and keep what it gave.
    fn release(&mut self) {
        if let Some(listener) = self.listener.take() {
            self.tails.push(listener.release());
        }
    }

    fn lose(&mut self, now: Instant) {
        self.release();
        self.lost = true;
        self.retry_at = Some(now + RETRY_INTERVAL);
    }

    fn listen(&mut self, place: Place<'_>, now: Instant) {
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

    /// How desktop sound and the microphone did in the whole recording.
    pub(crate) fn results(&self) -> [Heard; 2] {
        let ears = self.lock();
        [&ears.desktop, &ears.microphone].map(Ear::result)
    }

    /// Let go of every source. None is held once this returns. What they gave
    /// is still mixed.
    pub(crate) fn rest(&self) {
        let mut ears = self.lock();
        ears.microphone.release();
        ears.desktop.release();
    }

    /// Hold the sources that are wanted while the recording `runs`, and say how
    /// each fares. None is held before it has started, as nothing shows it until
    /// then, or while it is paused. Whatever is not to be held is let go of
    /// before this returns.
    pub(crate) fn tend(&self, wanted: &Wanted, runs: bool, now: Instant) -> Sources {
        let mut ears = self.lock();
        let Ears {
            desktop,
            microphone,
            turn,
        } = &mut *ears;
        let wanted_turn = wanted.microphone.as_ref().map(|microphone| microphone.turn);
        if *wanted != Wanted::default() {
            self.used.store(true, Ordering::Relaxed);
        }
        if *turn != wanted_turn {
            *turn = wanted_turn;
            microphone.release();
            microphone.lost = false;
        }
        if !runs {
            microphone.release();
        }
        if !runs || !wanted.desktop {
            desktop.release();
        }
        if runs && wanted.desktop {
            if desktop.listener.is_none() && desktop.retry_at.is_none_or(|at| now >= at) {
                desktop.listen(Place::Desktop, now);
            }
            if let Some(listener) = &mut desktop.listener {
                if listener.ended() || listener.quiet_for(now) > SILENT_FOR {
                    desktop.lose(now);
                } else {
                    desktop.lost &= !listener.heard();
                }
            }
        }
        if runs
            && !microphone.lost
            && let Some(Microphone { name, .. }) = &wanted.microphone
        {
            match name {
                Some(name) if microphone.listener.is_none() => microphone.listen(Place::Microphone(name), now),
                Some(_) => {}
                None => microphone.lose(now),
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
            turn: wanted_turn,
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

    /// A source that says of each sample how many tenths of a second after
    /// `origin` it was heard.
    #[cfg(test)]
    fn counting(origin: Instant) -> Self {
        let sound = Self::default();
        sound.lock().desktop.tails.push(Tail::counting(origin));
        sound
    }

    /// Add to `out` what the sources heard in the time that ends at `upto`.
    fn mix_into(&self, out: &mut [Frame], upto: Instant) {
        let mut ears = self.lock();
        let Ears {
            desktop, microphone, ..
        } = &mut *ears;
        for ear in [desktop, microphone] {
            ear.mix_into(out, upto);
        }
    }
}
