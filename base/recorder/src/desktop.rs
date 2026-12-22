// SPDX-License-Identifier: MIT
//! The desktop notification that says what became of a recording.

use crate::camera::Loss;
use crate::sound::Sources;
use crowbar_protocol::notifications::{BUS_NAME, CloseReason, OBJECT_PATH};
use crowbar_protocol::recorder::{Ending, Event, Saved, Source};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::Value;

const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const OFFER_INTERVAL: Duration = Duration::from_secs(5);
/// How often a card the desktop did not draw is sent in all.
const OFFERS: u32 = 6;

/// The words of a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    summary: &'static str,
    body: String,
}

fn reason(ending: Ending) -> Option<&'static str> {
    Some(match ending {
        Ending::Stopped | Ending::PersonStopped | Ending::TimeLimit | Ending::ShareEnded | Ending::TurnEnded => {
            return None;
        }
        Ending::Locked => "The recording stopped when the desktop locked.",
        Ending::WindowClosed => "The recording stopped when its window closed.",
        Ending::DisplayRemoved => "The recording stopped when its display went away.",
        Ending::LowDisk => "The recording stopped because the disk is almost full.",
        Ending::Failed => "The recording stopped because of a problem. What was recorded until then is saved.",
        Ending::Interrupted => "The recorder was interrupted. What was recorded until then is saved.",
    })
}

impl Notice {
    /// What to tell the person of an event, when it is one to tell.
    pub(crate) fn of(event: &Event) -> Option<Self> {
        match event {
            Event::State { .. } => None,
            Event::Saved(Saved { path, ending, .. }) => {
                let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
                let place = format!("Saved as {name} in Videos/Recordings.");
                Some(Self {
                    summary: "Recording saved",
                    body: reason(*ending).map_or(place.clone(), |reason| format!("{reason} {place}")),
                })
            }
            Event::Lost { message } => Some(Self {
                summary: "Recording not saved",
                body: message.clone(),
            }),
        }
    }
}

impl Notice {
    /// What to tell the person of a camera that gives nothing more.
    pub(crate) fn of_camera(loss: Loss) -> Self {
        let (summary, body) = match loss {
            Loss::Busy => (
                "Camera in use",
                "Another app is using the camera. Close it there, then turn the camera on again from the recording mark.",
            ),
            Loss::Gone => (
                "Camera lost",
                "The recording goes on without the camera. Turn it on again from the recording mark.",
            ),
        };
        Self {
            summary,
            body: body.into(),
        }
    }

    /// What to tell the person of the sources of sound that were just lost, in
    /// their own recording or one `for_thread`.
    pub(crate) fn of_sources(before: Sources, now: Sources, for_thread: bool) -> impl Iterator<Item = Self> {
        let lost = |before: Source, now: Source| now == Source::Lost && before != Source::Lost;
        let microphone = lost(before.microphone, now.microphone).then(|| Self {
            summary: "Microphone lost",
            body: if for_thread {
                "The Agent's recording goes on without it.".into()
            } else {
                "The recording goes on without the microphone. Turn it on again from the recording mark.".into()
            },
        });
        let desktop = lost(before.desktop, now.desktop).then(|| Self {
            summary: "Desktop sound lost",
            body: "The recording goes on without desktop sound, and records it again once it is back.".into(),
        });
        microphone.into_iter().chain(desktop)
    }
}

/// What the notifying thread is told.
pub(crate) enum Word {
    Notice(Notice),
    /// These followers of the shell's were told, and show a card in its place.
    Carded(Vec<u64>, Notice),
    /// A follower of the shell's went, by its ID.
    Left(u64),
    /// A recording has its first frame, which none gets while the desktop is locked.
    Began,
    /// A card went, by its ID, for a reason.
    Closed(u32, u32),
    /// Send what is waiting and end.
    Last,
}

/// Notices on their way to being seen. A card the desktop never drew is
/// offered again, [`OFFERS`] times at the most.
///
/// A shell told of a recording while the desktop is locked shows its card on
/// unlock. Until then the notice is kept, and it is sent if every follower
/// that was told goes first.
#[derive(Default)]
struct Outbox {
    waiting: Vec<(Notice, u32)>,
    out: Vec<(u32, Notice, u32)>,
    carded: Vec<(Vec<u64>, Notice)>,
}

impl Outbox {
    fn add(&mut self, notice: Notice) {
        self.waiting.push((notice, 0));
    }

    /// Whether nothing here changes with time.
    fn rests(&self) -> bool {
        self.waiting.is_empty() && self.carded.is_empty()
    }

    fn card(&mut self, shells: Vec<u64>, notice: Notice, unlocked: bool) {
        if !unlocked {
            self.carded.push((shells, notice));
        }
    }

    /// The desktop is unlocked, so every card is up or was.
    fn shown(&mut self) {
        self.carded.clear();
    }

    fn left(&mut self, shell: u64, unlocked: impl FnOnce() -> bool) {
        if !self.carded.iter().any(|(shells, _)| shells.contains(&shell)) {
            return;
        }
        if unlocked() {
            return self.shown();
        }
        for (mut shells, notice) in std::mem::take(&mut self.carded) {
            shells.retain(|other| *other != shell);
            if shells.is_empty() {
                self.add(notice);
            } else {
                self.carded.push((shells, notice));
            }
        }
    }

    fn closed(&mut self, id: u32, reason: u32) {
        if let Some(at) = self.out.iter().position(|(sent, ..)| *sent == id) {
            let (_, notice, offers) = self.out.swap_remove(at);
            if reason == CloseReason::Undefined.code() && offers < OFFERS {
                self.waiting.push((notice, offers));
            }
        }
    }

    /// Offer everything waiting. `show` gives a card's ID, or nothing when it
    /// could not be sent.
    fn offer(&mut self, mut show: impl FnMut(&Notice) -> Option<u32>) {
        for (notice, offers) in std::mem::take(&mut self.waiting) {
            match show(&notice) {
                Some(id) => self.out.push((id, notice, offers + 1)),
                None if offers + 1 < OFFERS => self.waiting.push((notice, offers + 1)),
                None => {}
            }
        }
    }
}

/// The person's notification service, connected to at the first card.
struct Bus {
    connection: Option<Connection>,
    words: SyncSender<Word>,
}

impl Bus {
    fn connect(&self) -> zbus::Result<Connection> {
        let connection = zbus::blocking::connection::Builder::session()?
            .method_timeout(CALL_TIMEOUT)
            .build()?;
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BUS_NAME)?
            .path(OBJECT_PATH)?
            .interface(BUS_NAME)?
            .member("NotificationClosed")?
            .build();
        let closes = MessageIterator::for_match_rule(rule, &connection, Some(16))?;
        let words = self.words.clone();
        std::thread::Builder::new()
            .name("recorder-closes".into())
            .spawn(move || {
                for message in closes.flatten() {
                    if let Ok((id, reason)) = message.body().deserialize()
                        && words.send(Word::Closed(id, reason)).is_err()
                    {
                        return;
                    }
                }
            })
            .map_err(|error| zbus::Error::InputOutput(error.into()))?;
        Ok(connection)
    }

    fn send(&mut self, notice: &Notice) -> zbus::Result<u32> {
        let connection = match self.connection.take().filter(|open| !open.inner().is_closed()) {
            Some(connection) => connection,
            None => self.connect()?,
        };
        let actions: [&str; 0] = [];
        let hints = HashMap::<&str, Value<'_>>::new();
        let id = connection
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(BUS_NAME),
                "Notify",
                &(
                    "Screen recording",
                    0u32,
                    "",
                    notice.summary,
                    notice.body.as_str(),
                    actions.as_slice(),
                    hints,
                    -1i32,
                ),
            )?
            .body()
            .deserialize()?;
        self.connection = Some(connection);
        Ok(id)
    }

    fn show(&mut self, notice: &Notice) -> Option<u32> {
        self.send(notice)
            .inspect_err(|error| eprintln!("Could not notify: {error}"))
            .ok()
    }
}

/// Sends notices from a thread of its own, so a slow desktop holds up nothing.
pub(crate) struct Notifier {
    words: SyncSender<Word>,
    done: Receiver<()>,
}

impl Notifier {
    /// `unlocked` tells whether the desktop can show a card. A notice waits
    /// until it can.
    pub(crate) fn start(unlocked: impl Fn() -> bool + Send + 'static) -> io::Result<Self> {
        let (words, told) = sync_channel(32);
        let (finished, done) = sync_channel(1);
        let mut bus = Bus {
            connection: None,
            words: words.clone(),
        };
        std::thread::Builder::new()
            .name("recorder-desktop".into())
            .spawn(move || {
                let mut outbox = Outbox::default();
                loop {
                    let word = if outbox.rests() {
                        told.recv().ok()
                    } else {
                        match told.recv_timeout(OFFER_INTERVAL) {
                            Ok(word) => Some(word),
                            Err(RecvTimeoutError::Timeout) => {
                                if unlocked() {
                                    outbox.shown();
                                    outbox.offer(|notice| bus.show(notice));
                                }
                                continue;
                            }
                            Err(RecvTimeoutError::Disconnected) => None,
                        }
                    };
                    match word {
                        Some(Word::Notice(notice)) => {
                            outbox.add(notice);
                            if unlocked() {
                                outbox.offer(|notice| bus.show(notice));
                            }
                        }
                        Some(Word::Carded(shells, notice)) => outbox.card(shells, notice, unlocked()),
                        Some(Word::Left(shell)) => outbox.left(shell, &unlocked),
                        Some(Word::Began) => outbox.shown(),
                        Some(Word::Closed(id, reason)) => outbox.closed(id, reason),
                        Some(Word::Last) | None => {
                            outbox.offer(|notice| bus.show(notice));
                            let _ = finished.try_send(());
                            return;
                        }
                    }
                }
            })?;
        Ok(Self { words, done })
    }

    pub(crate) fn sender(&self) -> SyncSender<Word> {
        self.words.clone()
    }

    /// Send the notices already given, waiting no longer than `most`.
    pub(crate) fn finish(self, most: Duration) {
        if self.words.try_send(Word::Last).is_ok() {
            let _ = self.done.recv_timeout(most);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};

    proptest! {
        #[test]
        fn a_notice_is_offered_until_its_card_is_drawn_and_never_after(
            fates in vec(vec(0..4_u32, 0..10), 1..5),
        ) {
            let mut outbox = Outbox::default();
            for (number, _) in fates.iter().enumerate() {
                outbox.add(Notice { summary: "", body: number.to_string() });
            }
            let mut offered = vec![0; fates.len()];
            let mut next_id = 0;
            for _ in 0..12 {
                let mut closes = Vec::new();
                outbox.offer(|notice| {
                    let number: usize = notice.body.parse().unwrap();
                    let fate = fates[number].get(offered[number]).copied().unwrap_or(1);
                    offered[number] += 1;
                    next_id += 1;
                    (fate != 0).then(|| {
                        closes.push((next_id, if fate == 3 { CloseReason::Undefined } else { CloseReason::Expired }));
                        next_id
                    })
                });
                for (id, reason) in closes {
                    outbox.closed(id, reason.code());
                }
            }
            for (fates, offered) in fates.iter().zip(offered) {
                let drawn = fates.iter().position(|fate| matches!(fate, 1 | 2)).unwrap_or(fates.len()) + 1;
                prop_assert_eq!(offered, drawn.min(OFFERS as usize));
            }
            prop_assert!(outbox.waiting.is_empty() && outbox.out.is_empty());
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Lock(bool),
        Wait,
        Leave(u64),
        Begin,
    }

    proptest! {
        #[test]
        fn a_carded_recording_is_notified_of_only_when_every_shell_told_goes_before_the_unlock(
            shells in 1..4_u64,
            starts_locked in any::<bool>(),
            steps in vec(prop_oneof![
                any::<bool>().prop_map(Step::Lock), Just(Step::Wait), (0..5_u64).prop_map(Step::Leave), Just(Step::Begin),
            ], 0..16),
        ) {
            let mut locked = starts_locked;
            let mut outbox = Outbox::default();
            let notice = Notice { summary: "", body: String::new() };
            outbox.card((0..shells).collect(), notice, !locked);
            let mut here: std::collections::BTreeSet<_> = (0..shells).collect();
            let (mut carded, mut notified) = (!locked, false);
            for step in steps {
                match step {
                    Step::Lock(now) => locked = now,
                    Step::Wait => {
                        if !locked {
                            outbox.shown();
                            carded |= !notified;
                        }
                    }
                    Step::Leave(shell) => {
                        outbox.left(shell, || !locked);
                        if here.remove(&shell) && !carded {
                            carded = !locked;
                            notified |= locked && here.is_empty();
                        }
                    }
                    Step::Begin if locked => {}
                    Step::Begin => {
                        outbox.shown();
                        carded |= !notified;
                    }
                }
                prop_assert_eq!(outbox.waiting.len(), usize::from(notified));
                prop_assert_eq!(outbox.rests(), carded, "{:?}", step);
                carded |= notified;
                if notified {
                    break;
                }
            }
        }
    }

    #[test]
    fn every_ending_says_where_the_file_is_and_all_but_a_stop_say_why() {
        let endings = [
            Ending::Stopped,
            Ending::Locked,
            Ending::WindowClosed,
            Ending::DisplayRemoved,
            Ending::LowDisk,
            Ending::Failed,
            Ending::Interrupted,
        ];
        let place = "Saved as recording-20261221-120000.mp4 in Videos/Recordings.";
        let mut bodies = std::collections::HashSet::new();
        for ending in endings {
            let notice = Notice::of(&Event::Saved(Saved {
                path: "/home/p/Videos/Recordings/recording-20261221-120000.mp4".into(),
                bytes: 7,
                ending,
            }))
            .unwrap();
            assert_eq!(notice.summary, "Recording saved");
            assert!(notice.body.ends_with(place), "{ending:?}: {}", notice.body);
            assert_eq!(notice.body == place, ending == Ending::Stopped);
            assert!(bodies.insert(notice.body), "{ending:?} says what another does");
        }
        let lost = Notice::of(&Event::Lost { message: "Why.".into() }).unwrap();
        assert_eq!((lost.summary, lost.body.as_str()), ("Recording not saved", "Why."));
    }
}
