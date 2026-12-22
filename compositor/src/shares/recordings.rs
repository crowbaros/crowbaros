//! Recordings the person's recorder makes for a thread.
//!
//! A thread's socket asks, Fulcrum decides here from the shares as they are,
//! and what it allows is a ticket for that one recording. The recorder
//! redeems the ticket on its own socket, and learns from the grant alone
//! whose recording it is and what is in it. The decision is made again then,
//! and at every turn and every capture while it records.

use std::{borrow::Cow, time::Instant};

use fulcrum_wire::{
    NewId,
    protocol::{
        crowbar_agent_v1::crowbar_agent_recording_v1::{self, missing, reason},
        crowbar_recorder_v1::crowbar_recorder_grant_v1::{self, ending},
    },
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    log,
    model::{
        capture::CaptureSourceKind,
        ids::{ClientId, parse_window_id, window_id},
        shares::{
            RecordingCover,
            recordings::{
                MAX_RECORDING_SECONDS, NamedMicrophone, RecordedTarget, Recording, RecordingEnd, RecordingRefusal,
                SpentShare, Stage, TICKET_LASTS, WantedRecording, new_secret,
            },
        },
    },
};

/// A request for a recording, as it came.
pub(crate) struct AskedRecording {
    pub(crate) thread: Option<String>,
    /// Whether Lever's own process asks, and none that a thread runs.
    pub(crate) from_lever: bool,
    pub(crate) window: Option<String>,
    pub(crate) display: Option<String>,
    pub(crate) desktop_sound: u32,
    pub(crate) seconds: u32,
    pub(crate) microphone: [Option<String>; 3],
}

fn refusal_words(refusal: RecordingRefusal) -> (u32, u32) {
    let reason = match refusal {
        RecordingRefusal::NotShared { picture, desktop_sound } => {
            let picture = if picture { missing::PICTURE } else { 0 };
            let desktop_sound = if desktop_sound { missing::DESKTOP_SOUND } else { 0 };
            return (reason::NOT_SHARED, picture | desktop_sound);
        }
        RecordingRefusal::Locked => reason::LOCKED,
        RecordingRefusal::Stopped => reason::STOPPED,
        RecordingRefusal::NotFound => reason::NOT_FOUND,
        RecordingRefusal::Declined => reason::DECLINED,
        RecordingRefusal::Busy => reason::BUSY,
        RecordingRefusal::Recording => reason::RECORDING,
        RecordingRefusal::InvalidRequest => reason::INVALID_REQUEST,
        RecordingRefusal::Unavailable => reason::UNAVAILABLE,
    };
    (reason, 0)
}

impl State {
    /// A thread's socket asks for a recording. The answer comes on the object
    /// `id`, at once or once the person answered an ask for its microphone.
    pub(crate) fn thread_asks_to_record(
        &mut self,
        client_id: ClientId,
        id: NewId,
        version: u32,
        asked: AskedRecording,
    ) -> Result<(), ProtocolError> {
        self.dispatching_client(client_id).create(
            id,
            Cow::Borrowed(crowbar_agent_recording_v1::NAME),
            Some(&crowbar_agent_recording_v1::INFO),
            version,
            ObjectKind::AgentRecording,
        )?;
        let asker = (client_id, id.0);
        let wanted = match self.may_ask_to_record(asked) {
            Ok(wanted) => wanted,
            Err(refusal) => {
                self.refuse_recording(asker, refusal);
                return Ok(());
            }
        };
        if wanted.microphone.is_some() {
            log::info!("a recording for {} asks for a microphone", wanted.thread);
            self.shares.recordings_mut().begin(asker, wanted, Stage::Asking);
            if let Some(client) = self.client_mut(client_id) {
                client.send(id.0, crowbar_agent_recording_v1::Event::Asking);
            }
        } else {
            let number = self.shares.recordings_mut().begin(asker, wanted, Stage::Answered(true));
            self.settle_answered_recording(number, true);
        }
        Ok(())
    }

    fn may_ask_to_record(&mut self, asked: AskedRecording) -> Result<WantedRecording, RecordingRefusal> {
        let (Some(thread), true) = (asked.thread, asked.from_lever) else {
            return Err(RecordingRefusal::Unavailable);
        };
        let target = match (asked.window, asked.display) {
            (Some(id), None) => RecordedTarget::Window(parse_window_id(&id).ok_or(RecordingRefusal::InvalidRequest)?),
            (None, Some(name)) if !name.is_empty() => RecordedTarget::Display(name),
            _ => return Err(RecordingRefusal::InvalidRequest),
        };
        let [serial, name, description] = asked.microphone;
        let microphone =
            NamedMicrophone::read(serial, name, description).map_err(|()| RecordingRefusal::InvalidRequest)?;
        if !(1..=MAX_RECORDING_SECONDS).contains(&asked.seconds) || asked.desktop_sound > 1 {
            return Err(RecordingRefusal::InvalidRequest);
        }
        let wanted = WantedRecording {
            thread,
            target,
            desktop_sound: asked.desktop_sound == 1,
            microphone,
            seconds: asked.seconds,
        };
        self.expire_recordings();
        if self.shares.recordings().thread_is_busy(&wanted.thread) {
            return Err(RecordingRefusal::Busy);
        }
        self.may_begin(&wanted)?;
        Ok(wanted)
    }

    /// What covers `wanted` if it can begin now: its shares allow it, and no
    /// other recording runs, the person's or a thread's.
    fn may_begin(&self, wanted: &WantedRecording) -> Result<RecordingCover, RecordingRefusal> {
        let cover = self.decide_recording(wanted, &[])?;
        if self.shares.recordings().any_running() || self.recorder_records() {
            return Err(RecordingRefusal::Recording);
        }
        Ok(cover)
    }

    /// Refuses each request that waits for the person's answer and could not
    /// begin whatever that is, so that nobody is asked for nothing.
    pub(crate) fn refuse_moot_recordings(&mut self) {
        let moot: Vec<(u64, RecordingRefusal)> = self
            .shares
            .recordings()
            .iter()
            .filter(|recording| recording.stage == Stage::Asking)
            .filter_map(|recording| Some((recording.id, self.may_begin(&recording.wanted).err()?)))
            .collect();
        for (id, refusal) in moot {
            self.shares.recordings_mut().set_stage(id, Stage::Refused(refusal));
        }
    }

    /// Whether `wanted` may be recorded now, but for its microphone. `spent`
    /// is what a recording under way has used up. This is the one place that
    /// decides it.
    fn decide_recording(
        &self,
        wanted: &WantedRecording,
        spent: &[SpentShare],
    ) -> Result<RecordingCover, RecordingRefusal> {
        if self.agent_input_stopped() {
            return Err(RecordingRefusal::Stopped);
        }
        if self.locked() {
            return Err(RecordingRefusal::Locked);
        }
        let (owned, place, shown_workspace) = match &wanted.target {
            RecordedTarget::Window(surface) => {
                let there = self
                    .window_stack()
                    .iter()
                    .any(|window| window.surface == *surface && !self.is_agent_window(window.surface));
                if !there {
                    return Err(RecordingRefusal::NotFound);
                }
                (
                    self.thread_owns_window(&wanted.thread, *surface),
                    self.window_display_and_workspace_for_use(*surface),
                    self.workspace(),
                )
            }
            RecordedTarget::Display(name) => {
                let output = self
                    .outputs()
                    .iter()
                    .find(|output| output.name == *name)
                    .ok_or(RecordingRefusal::NotFound)?;
                (false, None, self.workspace_on_output(output.number))
            }
        };
        let place = place
            .as_ref()
            .map(|(display, workspace)| (display.as_str(), *workspace));
        let cover = self
            .shares
            .recording_cover(wanted, owned, (place, shown_workspace), spent);
        if cover.picture && cover.desktop_sound {
            Ok(cover)
        } else {
            Err(RecordingRefusal::NotShared {
                picture: !cover.picture,
                desktop_sound: !cover.desktop_sound,
            })
        }
    }

    /// Gives a ticket for a recording whose microphone, if it has one, the
    /// person answered for, once the shares are looked at again.
    fn settle_answered_recording(&mut self, id: u64, yes: bool) {
        let Some(recording) = self.shares.recordings().get(id) else {
            return;
        };
        let secret = if yes {
            self.may_begin(&recording.wanted)
                .and_then(|_| new_secret().map_err(|_| RecordingRefusal::Unavailable))
        } else {
            Err(RecordingRefusal::Declined)
        };
        let asker = recording.asker();
        let stage = match secret {
            Ok(secret) => {
                if let Some((client, object)) = asker
                    && let Some(client) = self.client_mut(client)
                {
                    client.send(
                        object,
                        crowbar_agent_recording_v1::Event::Ticket { ticket: secret.clone() },
                    );
                }
                Stage::Ticket {
                    secret,
                    until: Instant::now() + TICKET_LASTS,
                }
            }
            Err(refusal) => Stage::Refused(refusal),
        };
        self.shares.recordings_mut().set_stage(id, stage);
    }

    fn refuse_recording(&mut self, (client, object): (ClientId, u32), refusal: RecordingRefusal) {
        let (reason, missing) = refusal_words(refusal);
        if let Some(client) = self.client_mut(client) {
            client.send(object, crowbar_agent_recording_v1::Event::Refused { reason, missing });
        }
    }

    /// Whoever asked for a recording let go of it, which ends it.
    pub(crate) fn thread_recording_let_go(&mut self, asker: (ClientId, u32)) {
        self.shares.recordings_mut().asker_gone(asker);
    }

    /// The recorder redeems `ticket`. What it may record, or that it may not,
    /// comes on the object `id`.
    pub(crate) fn redeem_recording(
        &mut self,
        client_id: ClientId,
        id: NewId,
        version: u32,
        ticket: &str,
    ) -> Result<(), ProtocolError> {
        let granted = self.grant_recording(ticket);
        self.dispatching_client(client_id).create(
            id,
            Cow::Borrowed(crowbar_recorder_grant_v1::NAME),
            Some(&crowbar_recorder_grant_v1::INFO),
            version,
            ObjectKind::RecorderGrant(granted.as_ref().map(|(recording, _)| *recording)),
        )?;
        let event = match granted {
            Some((recording, key)) => {
                self.shares.recordings_mut().add_grant(recording, (client_id, id.0));
                self.shares.recordings().get(recording).map(|recording| {
                    let wanted = &recording.wanted;
                    let (window_id, display) = match &wanted.target {
                        RecordedTarget::Window(surface) => (Some(window_id(*surface)), None),
                        RecordedTarget::Display(name) => (None, Some(name.clone())),
                    };
                    let microphone = wanted.microphone.as_ref();
                    crowbar_recorder_grant_v1::Event::Granted {
                        key,
                        thread: wanted.thread.clone(),
                        window_id,
                        display,
                        desktop_sound: u32::from(wanted.desktop_sound),
                        seconds: wanted.seconds,
                        microphone: microphone.map(|named| named.serial.clone()),
                        microphone_name: microphone.map(|named| named.name.clone()),
                        microphone_description: microphone.map(|named| named.description.clone()),
                    }
                })
            }
            None => None,
        };
        if let Some(client) = self.client_mut(client_id) {
            client.send(id.0, event.unwrap_or(crowbar_recorder_grant_v1::Event::Refused));
        }
        Ok(())
    }

    /// The recording a ticket starts or a key goes on with, and its key. A
    /// ticket is used up whatever comes of it.
    fn grant_recording(&mut self, ticket: &str) -> Option<(u64, String)> {
        let recordings = self.shares.recordings();
        if let Some(id) = recordings.with_key(ticket) {
            return self.recording_goes_on(id).then(|| (id, ticket.to_string()));
        }
        let id = recordings.with_ticket(ticket, Instant::now())?;
        let wanted = recordings.get(id)?.wanted.clone();
        let decided = self
            .may_begin(&wanted)
            .and_then(|cover| Ok((cover, new_secret().map_err(|_| RecordingRefusal::Unavailable)?)));
        match decided {
            Ok((cover, key)) => {
                for share in &cover.spends {
                    self.shares.spend(&wanted.thread, share);
                }
                log::info!("a recording for {} starts", wanted.thread);
                let stage = Stage::Running {
                    key: key.clone(),
                    spent: cover.spends,
                    idle_since: None,
                };
                self.shares.recordings_mut().set_stage(id, stage);
                Some((id, key))
            }
            Err(refusal) => {
                self.shares.recordings_mut().set_stage(id, Stage::Refused(refusal));
                None
            }
        }
    }

    /// The recorder let go of a grant's object.
    pub(crate) fn recorder_grant_let_go(&mut self, object: (ClientId, u32)) {
        self.shares.recordings_mut().grant_gone(object);
    }

    /// The person answered the ask for a recording's microphone.
    pub(crate) fn recording_microphone_answered(&mut self, id: u64, yes: bool) {
        self.shares.recordings_mut().answer(id, yes);
    }

    /// What a recording shows.
    pub(crate) fn recorded_source(&self, id: u64) -> CaptureSourceKind {
        let Some(recording) = self.shares.recordings().get(id) else {
            return CaptureSourceKind::Closed;
        };
        match &recording.wanted.target {
            RecordedTarget::Window(surface) => CaptureSourceKind::Window(*surface),
            RecordedTarget::Display(name) => self
                .outputs()
                .iter()
                .find(|output| output.name == *name)
                .map_or(CaptureSourceKind::Closed, |output| {
                    CaptureSourceKind::Output(output.number)
                }),
        }
    }

    /// Whether a recording under way is still allowed.
    pub(crate) fn recording_goes_on(&self, id: u64) -> bool {
        self.recording_end(id).is_none()
    }

    /// Why a recording may not go on, or `None` while it may.
    fn recording_end(&self, id: u64) -> Option<RecordingEnd> {
        let Some(Recording {
            wanted,
            stage: Stage::Running { spent, .. },
            ..
        }) = self.shares.recordings().get(id)
        else {
            return Some(RecordingEnd::Other);
        };
        match self.decide_recording(wanted, spent) {
            Ok(cover) if cover.spends.is_empty() => None,
            Ok(_) | Err(RecordingRefusal::NotShared { .. }) => Some(RecordingEnd::Share),
            Err(RecordingRefusal::Stopped) => Some(RecordingEnd::Stopped),
            Err(_) => Some(RecordingEnd::Other),
        }
    }

    /// The thread a recording is for.
    pub(crate) fn recording_thread(&self, id: u64) -> Option<&str> {
        self.shares
            .recordings()
            .get(id)
            .map(|recording| recording.wanted.thread.as_str())
    }

    fn expire_recordings(&mut self) {
        let sessions = self.recordings_with_sessions();
        self.shares
            .recordings_mut()
            .expire(Instant::now(), |id| sessions.contains(&id));
    }

    /// Follows the person's answers and the shares, once a turn: gives the
    /// tickets that are due, and ends each recording that nothing allows any
    /// more. Returns the recordings that ended, whose sessions are to stop.
    pub(crate) fn settle_thread_recordings(&mut self) -> Vec<u64> {
        if self.shares.recordings().iter().next().is_none() {
            return Vec::new();
        }
        self.expire_recordings();
        let answered: Vec<(u64, bool)> = self
            .shares
            .recordings()
            .iter()
            .filter_map(|recording| match recording.stage {
                Stage::Answered(yes) => Some((recording.id, yes)),
                _ => None,
            })
            .collect();
        for (id, yes) in answered {
            self.settle_answered_recording(id, yes);
        }
        let ended: Vec<(u64, RecordingEnd)> = self
            .shares
            .recordings()
            .iter()
            .filter(|recording| matches!(recording.stage, Stage::Running { .. }))
            .filter_map(|recording| Some((recording.id, self.recording_end(recording.id)?)))
            .collect();
        for (id, end) in ended {
            self.shares.recordings_mut().set_stage(id, Stage::Ended(end));
        }
        let over = self.shares.recordings_mut().take_over();
        for recording in &over {
            self.recording_is_over(recording);
        }
        over.iter().map(|recording| recording.id).collect()
    }

    fn recording_is_over(&mut self, recording: &Recording) {
        let end = match recording.stage {
            Stage::Refused(refusal) => {
                if let Some(asker) = recording.asker() {
                    self.refuse_recording(asker, refusal);
                }
                return;
            }
            Stage::Ended(end) => end,
            _ => return,
        };
        log::info!("a recording for {} ends: {end:?}", recording.wanted.thread);
        let ending = match end {
            RecordingEnd::Share => Some(ending::SHARE_ENDED),
            RecordingEnd::Turn => Some(ending::TURN_ENDED),
            RecordingEnd::Stopped => Some(ending::STOPPED),
            RecordingEnd::Other => None,
        };
        if let Some(ending) = ending {
            for &(client, object) in recording.grants() {
                if let Some(client) = self.client_mut(client) {
                    client.send(object, crowbar_recorder_grant_v1::Event::Ended { ending });
                }
            }
        }
    }
}
