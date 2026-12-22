//! What threads ask the recorder to record for them: each request, the ask
//! for its microphone, its ticket, and the recording made under it.
//!
//! Whether a recording is allowed is decided from the shares, in
//! `src/shares/recordings.rs`. Nothing here allows one. A request for a
//! microphone leaves [`Stage::Asking`] by [`Recordings::answer`] alone, which
//! the ask calls for the person's own yes or no.

use std::time::{Duration, Instant};

use crate::model::{
    ids::{ClientId, SurfaceId},
    shares::ShareTarget,
};

/// The longest a thread's recording may be.
pub(crate) const MAX_RECORDING_SECONDS: u32 = 600;
/// How long a ticket can be used.
pub(crate) const TICKET_LASTS: Duration = Duration::from_secs(10);
/// How long a recording may go with no session of the recorder's.
const IDLE_LIMIT: Duration = Duration::from_secs(10);
/// Longest name or description of a microphone, in bytes.
const MAX_MICROPHONE_BYTES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordedTarget {
    Window(SurfaceId),
    Display(String),
}

impl RecordedTarget {
    /// The share that lets a thread see it.
    pub(crate) fn share(&self) -> ShareTarget {
        match self {
            Self::Window(surface) => ShareTarget::Window(*surface),
            Self::Display(name) => ShareTarget::Display(name.clone()),
        }
    }
}

/// A microphone as PipeWire knows it. Two can have one name, and no two have
/// one serial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NamedMicrophone {
    pub(crate) serial: String,
    pub(crate) name: String,
    pub(crate) description: String,
}

impl NamedMicrophone {
    /// The microphone of a request's three words, `None` where it names none.
    /// An error is a request that names half of one.
    pub(crate) fn read(
        serial: Option<String>,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Option<Self>, ()> {
        let fits = |word: &str| !word.trim().is_empty() && word.len() <= MAX_MICROPHONE_BYTES;
        match (serial, name, description) {
            (None, None, None) => Ok(None),
            (Some(serial), Some(name), Some(description))
                if serial.len() <= 20
                    && !serial.is_empty()
                    && serial.bytes().all(|byte| byte.is_ascii_digit())
                    && fits(&name)
                    && fits(&description) =>
            {
                Ok(Some(Self {
                    serial,
                    name,
                    description,
                }))
            }
            _ => Err(()),
        }
    }
}

/// Everything one recording is to be. A ticket stands for all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WantedRecording {
    pub(crate) thread: String,
    pub(crate) target: RecordedTarget,
    pub(crate) desktop_sound: bool,
    pub(crate) microphone: Option<NamedMicrophone>,
    pub(crate) seconds: u32,
}

/// Why a recording that ran is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecordingEnd {
    /// What allowed it ended.
    Share,
    /// Its thread's turn, or the thread, ended.
    Turn,
    /// The person stopped the Agent, or whoever asked for it let go of it.
    Stopped,
    /// The desktop locked, its window closed, or its display went. The
    /// recorder learns that in its own way.
    Other,
}

/// Why there is no ticket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecordingRefusal {
    NotShared { picture: bool, desktop_sound: bool },
    Locked,
    Stopped,
    NotFound,
    Declined,
    Busy,
    Recording,
    InvalidRequest,
    Unavailable,
}

/// A share for once that a recording used up: it lasts as long as the
/// recording, unless it is revoked.
pub(crate) type SpentShare = (ShareTarget, Option<String>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Its microphone waits for the person's answer.
    Asking,
    Answered(bool),
    Ticket {
        secret: String,
        until: Instant,
    },
    Running {
        key: String,
        spent: Vec<SpentShare>,
        idle_since: Option<Instant>,
    },
    Ended(RecordingEnd),
    Refused(RecordingRefusal),
}

pub(crate) struct Recording {
    pub(crate) id: u64,
    pub(crate) wanted: WantedRecording,
    pub(crate) stage: Stage,
    /// The object of the client that asked, while it is there.
    asker: Option<(ClientId, u32)>,
    /// The recorder's grant objects.
    grants: Vec<(ClientId, u32)>,
}

impl Recording {
    pub(crate) fn asker(&self) -> Option<(ClientId, u32)> {
        self.asker
    }

    pub(crate) fn grants(&self) -> &[(ClientId, u32)] {
        &self.grants
    }

    fn is_over(&self) -> bool {
        matches!(self.stage, Stage::Ended(_) | Stage::Refused(_))
    }
}

#[derive(Default)]
pub(crate) struct Recordings {
    next: u64,
    kept: Vec<Recording>,
}

impl Recordings {
    /// Keeps a request at `stage` and gives its number.
    pub(crate) fn begin(&mut self, asker: (ClientId, u32), wanted: WantedRecording, stage: Stage) -> u64 {
        self.next += 1;
        self.kept.push(Recording {
            id: self.next,
            wanted,
            stage,
            asker: Some(asker),
            grants: Vec::new(),
        });
        self.next
    }

    pub(crate) fn get(&self, id: u64) -> Option<&Recording> {
        self.kept.iter().find(|recording| recording.id == id)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Recording> {
        self.kept.iter()
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Recording> {
        self.kept.iter_mut().find(|recording| recording.id == id)
    }

    /// Whether `thread` waits for an answer, holds a ticket, or records.
    pub(crate) fn thread_is_busy(&self, thread: &str) -> bool {
        self.kept
            .iter()
            .any(|recording| recording.wanted.thread == thread && !recording.is_over())
    }

    pub(crate) fn any_running(&self) -> bool {
        self.kept
            .iter()
            .any(|recording| matches!(recording.stage, Stage::Running { .. }))
    }

    /// The person answered the ask for this recording's microphone. An answer
    /// to a request that no longer asks changes nothing.
    pub(crate) fn answer(&mut self, id: u64, yes: bool) {
        if let Some(recording) = self.get_mut(id)
            && recording.stage == Stage::Asking
        {
            recording.stage = Stage::Answered(yes);
        }
    }

    pub(crate) fn set_stage(&mut self, id: u64, stage: Stage) {
        if let Some(recording) = self.get_mut(id) {
            recording.stage = stage;
        }
    }

    /// The recording whose ticket is `secret`, if it can still be used.
    pub(crate) fn with_ticket(&self, secret: &str, now: Instant) -> Option<u64> {
        self.kept
            .iter()
            .find(|recording| {
                matches!(&recording.stage, Stage::Ticket { secret: held, until } if held == secret && now < *until)
            })
            .map(|recording| recording.id)
    }

    /// The recording under way whose key is `key`.
    pub(crate) fn with_key(&self, key: &str) -> Option<u64> {
        self.kept
            .iter()
            .find(|recording| matches!(&recording.stage, Stage::Running { key: held, .. } if held == key))
            .map(|recording| recording.id)
    }

    pub(crate) fn add_grant(&mut self, id: u64, object: (ClientId, u32)) {
        if let Some(recording) = self.get_mut(id) {
            recording.grants.push(object);
        }
    }

    /// Ends every request and recording `picks` names, as `end`.
    pub(crate) fn end_where(&mut self, end: RecordingEnd, picks: impl Fn(&Recording) -> bool) {
        for recording in &mut self.kept {
            if recording.is_over() || !picks(recording) {
                continue;
            }
            recording.stage = match (&recording.stage, end) {
                (Stage::Running { .. }, end) => Stage::Ended(end),
                (_, RecordingEnd::Stopped) => Stage::Refused(RecordingRefusal::Stopped),
                (_, _) => Stage::Refused(RecordingRefusal::Unavailable),
            };
        }
    }

    /// Notes which recordings have a session, and ends those that have had
    /// none for too long. Tickets nobody used in time go too.
    pub(crate) fn expire(&mut self, now: Instant, has_session: impl Fn(u64) -> bool) {
        for recording in &mut self.kept {
            match &mut recording.stage {
                Stage::Running { idle_since, .. } => {
                    if has_session(recording.id) {
                        *idle_since = None;
                    } else if now.saturating_duration_since(*idle_since.get_or_insert(now)) >= IDLE_LIMIT {
                        recording.stage = Stage::Ended(RecordingEnd::Stopped);
                    }
                }
                Stage::Ticket { until, .. } if now >= *until => {
                    recording.stage = Stage::Refused(RecordingRefusal::Unavailable);
                }
                _ => {}
            }
        }
    }

    /// Everything that is over, which is kept no longer.
    pub(crate) fn take_over(&mut self) -> Vec<Recording> {
        let (over, kept) = std::mem::take(&mut self.kept).into_iter().partition(Recording::is_over);
        self.kept = kept;
        over
    }

    /// The object that asked is gone, and what it asked for goes with it.
    pub(crate) fn asker_gone(&mut self, asker: (ClientId, u32)) {
        self.let_go(|held| held == asker);
    }

    fn let_go(&mut self, gone: impl Fn((ClientId, u32)) -> bool) {
        self.end_where(RecordingEnd::Stopped, |recording| recording.asker.is_some_and(&gone));
        for recording in &mut self.kept {
            recording.asker = recording.asker.filter(|asker| !gone(*asker));
        }
    }

    pub(crate) fn grant_gone(&mut self, object: (ClientId, u32)) {
        for recording in &mut self.kept {
            recording.grants.retain(|grant| *grant != object);
        }
    }

    pub(crate) fn client_gone(&mut self, client: ClientId) {
        self.let_go(|(held, _)| held == client);
        for recording in &mut self.kept {
            recording.grants.retain(|grant| grant.0 != client);
        }
    }

    /// Shares for once that recordings of `thread`, or of every thread, used
    /// up are revoked where `revoked` says so.
    pub(crate) fn revoke_spent(&mut self, thread: Option<&str>, revoked: impl Fn(&SpentShare) -> bool) {
        for recording in &mut self.kept {
            if let Stage::Running { spent, .. } = &mut recording.stage
                && thread.is_none_or(|thread| recording.wanted.thread == thread)
            {
                spent.retain(|share| !revoked(share));
            }
        }
    }
}

/// 128 bits from the kernel, in hexadecimal. An error is a kernel that gives
/// none, and then nothing may be allowed.
pub(crate) fn new_secret() -> Result<String, rustix::io::Errno> {
    let mut bytes = [0_u8; 16];
    let mut filled = 0;
    while filled < bytes.len() {
        match rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty()) {
            Ok(0) => return Err(rustix::io::Errno::IO),
            Ok(count) => filled += count,
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(thread: &str) -> WantedRecording {
        WantedRecording {
            thread: thread.into(),
            target: RecordedTarget::Window(7),
            desktop_sound: false,
            microphone: None,
            seconds: 60,
        }
    }

    #[test]
    fn only_a_request_that_asks_can_be_answered() {
        let now = Instant::now();
        let ticket = Stage::Ticket {
            secret: "s".into(),
            until: now + TICKET_LASTS,
        };
        let running = Stage::Running {
            key: "k".into(),
            spent: Vec::new(),
            idle_since: None,
        };
        for stage in [
            Stage::Answered(false),
            ticket,
            running,
            Stage::Ended(RecordingEnd::Share),
            Stage::Refused(RecordingRefusal::Declined),
        ] {
            let mut recordings = Recordings::default();
            let id = recordings.begin((1, 2), wanted("t"), stage.clone());
            recordings.answer(id, true);
            assert_eq!(recordings.get(id).unwrap().stage, stage);
        }
    }

    #[test]
    fn a_ticket_is_good_for_ten_seconds_and_a_recording_goes_ten_without_a_session() {
        let start = Instant::now();
        let mut recordings = Recordings::default();
        let ticket = Stage::Ticket {
            secret: "s".into(),
            until: start + TICKET_LASTS,
        };
        let id = recordings.begin((1, 2), wanted("t"), ticket);
        let just_before = start + TICKET_LASTS.checked_sub(Duration::from_millis(1)).unwrap();
        assert_eq!(recordings.with_ticket("s", just_before), Some(id));
        assert_eq!(recordings.with_ticket("s", start + TICKET_LASTS), None);
        assert_eq!(recordings.with_ticket("other", start), None);
        assert_eq!(recordings.with_key("s"), None);

        recordings.set_stage(
            id,
            Stage::Running {
                key: "k".into(),
                spent: Vec::new(),
                idle_since: None,
            },
        );
        assert_eq!(recordings.with_ticket("s", start), None);
        recordings.expire(start, |_| false);
        recordings.expire(start + IDLE_LIMIT / 2, |_| true);
        recordings.expire(start + IDLE_LIMIT, |_| false);
        recordings.expire(start + IDLE_LIMIT + IDLE_LIMIT / 2, |_| false);
        assert!(recordings.any_running());
        recordings.expire(start + IDLE_LIMIT * 2, |_| false);
        assert!(!recordings.any_running());
        assert_eq!(recordings.take_over().len(), 1);
        assert!(!recordings.thread_is_busy("t"));
    }

    #[test]
    fn no_two_secrets_are_alike() {
        let secrets: std::collections::HashSet<_> = (0..1000).map(|_| new_secret().unwrap()).collect();
        assert_eq!(secrets.len(), 1000);
        assert!(secrets.iter().all(|secret| secret.len() == 32));
    }

    #[test]
    fn a_microphone_is_named_whole_or_not_at_all() {
        let word = |text: &str| Some(text.to_string());
        assert_eq!(NamedMicrophone::read(None, None, None), Ok(None));
        assert!(
            NamedMicrophone::read(word("58"), word("alsa"), word("Desk"))
                .unwrap()
                .is_some()
        );
        for (serial, name, description) in [
            (None, word("alsa"), word("Desk")),
            (word("58"), None, word("Desk")),
            (word("58"), word("alsa"), None),
            (word(""), word("alsa"), word("Desk")),
            (word("5a"), word("alsa"), word("Desk")),
            (word("58"), word("alsa"), word("  ")),
            (word("58"), word("alsa"), Some("x".repeat(MAX_MICROPHONE_BYTES + 1))),
        ] {
            assert!(NamedMicrophone::read(serial, name, description).is_err());
        }
    }
}
