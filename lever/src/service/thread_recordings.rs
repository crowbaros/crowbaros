//! The steps of a thread's recording. Its tool starts it, and waits for the
//! share card, for the person's answer to Fulcrum's ask for a microphone, and
//! for the first picture. The tool that stops it waits for the file. It is an
//! act of the turn it was started in, and the act says what became of it,
//! whoever ended it.
//!
//! Fulcrum ends a recording when what allowed it does. Lever lets go of it
//! too, with the turn, on a Stop, and when it ends itself.

use super::Service;
use super::captures::{Entry, Finished, Stage, Waiter};
use super::own_act::OwnAct;
use super::shares::WaitingShare;
use super::wire::{Broadcast, Effects, PeerReply, RequestOutcome, mcp_result, ok_reply, share_request_event, unix_now};
use crate::log::Log;
use crate::mcp;
use crate::recorder::{Asked, Found, News, Outcome, Places, Target, look_for};
use crate::sys;
use crowbar_protocol::lever::{
    ActState, RECORDING_ACT, RecordingSound, SHARE_KIND_DISPLAY, SHARE_KIND_RECORD_DISPLAY, SHARE_KIND_RECORD_SOUND,
    SHARE_KIND_RECORD_WINDOW, SHARE_KIND_WINDOW, ShareRequestState, ShareRequestWire, ThreadRecording,
};
use crowbar_protocol::recorder::{Ending, Heard, Made, SAVE_LIMIT, THREAD_LIMIT, THREAD_USUAL};
use serde_json::Value;
#[cfg(any(test, feature = "test-support"))]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NO_ANSWER: &str = "The person did not answer in time, so nothing was recorded. Try again when they are there, or record without what they are asked for.";
const NOTHING_RUNS: &str = "Nothing is being recorded for this thread.";
const ENDED_BY_PERSON: &str = "The person ended your last recording, so nothing more is recorded in this turn. Ask them what they want before you record again.";

/// Who asks for a recording.
pub(super) struct RecordingCaller<'a> {
    pub(super) peer: u64,
    pub(super) thread: &'a str,
    pub(super) turn: u64,
}

/// Reads the arguments of `start_recording`.
fn parse(arguments: &Value) -> Result<Asked, String> {
    let given = arguments
        .as_object()
        .ok_or("start_recording takes an object with a window or a display.")?;
    let known = ["window", "display", "desktop_sound", "microphone", "seconds"];
    if let Some(other) = given.keys().find(|key| !known.contains(&key.as_str())) {
        return Err(format!("start_recording does not take '{other}'."));
    }
    let word = |key: &str| match given.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(word)) if !word.trim().is_empty() => Ok(Some(word.trim().to_owned())),
        Some(_) => Err(format!("'{key}' must be a string that is not empty.")),
    };
    let switch = |key: &str| match given.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(format!("'{key}' must be true or false.")),
    };
    let target = match (word("window")?, word("display")?) {
        (Some(id), None) if super::coords::is_valid_window_id(&id) => Target::Window(id),
        (Some(id), None) => {
            return Err(format!(
                "{id:?} is not a window ID. They look like \"0x5\" in desktop_context."
            ));
        }
        (None, Some(name)) => Target::Display(name),
        _ => return Err("Give either a window or a display.".into()),
    };
    let most = THREAD_LIMIT.as_secs();
    let seconds = match given.get("seconds") {
        None | Some(Value::Null) => THREAD_USUAL.as_secs(),
        Some(seconds) => seconds
            .as_u64()
            .filter(|seconds| (1..=most).contains(seconds))
            .ok_or_else(|| format!("'seconds' must be a whole number from 1 to {most}."))?,
    };
    Ok(Asked {
        target,
        desktop_sound: switch("desktop_sound")?,
        microphone: switch("microphone")?,
        seconds: u32::try_from(seconds).unwrap_or(u32::MAX),
    })
}

fn clock(millis: u64) -> String {
    let seconds = millis / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn why(ending: Ending) -> &'static str {
    match ending {
        Ending::Stopped => "It ended when you stopped it.",
        Ending::PersonStopped => "The person stopped it.",
        Ending::TimeLimit => "It reached its longest time.",
        Ending::ShareEnded => "It stopped early, because the person ended a share it needed.",
        Ending::TurnEnded => "It ended with the turn.",
        Ending::Locked => "It stopped early, because the desktop locked.",
        Ending::WindowClosed => "It stopped early, because the window closed.",
        Ending::DisplayRemoved => "It stopped early, because the display went away.",
        Ending::LowDisk => "It stopped early, because the disk is almost full.",
        Ending::Failed => "It stopped early, because something failed.",
        Ending::Interrupted => "It stopped early, because the recorder was interrupted.",
    }
}

/// How a source did, never saying that one was heard that was not.
fn source_words(name: &str, heard: Heard) -> String {
    let Heard { heard_ms, silent, lost } = heard;
    match (heard_ms, silent, lost) {
        (0, ..) => format!("{name}: missing. Nothing of it is in the recording."),
        (_, true, false) => format!("{name}: recorded, and it was silent."),
        (_, true, true) => format!("{name}: silent for {}, and then lost.", clock(heard_ms)),
        (_, false, true) => format!("{name}: heard for {}, and then lost.", clock(heard_ms)),
        (_, false, false) => format!("{name}: heard for {}.", clock(heard_ms)),
    }
}

/// What the Agent is told of a recording that was made.
fn made_text(what: &str, made: &Made) -> String {
    let mut lines = vec![
        format!("Recorded {what} for {}. {}", clock(made.length_ms), why(made.ending)),
        format!("File: {}", made.path),
    ];
    lines.extend(made.desktop_sound.map(|heard| source_words("Desktop sound", heard)));
    lines.extend(made.microphone.map(|heard| source_words("Microphone", heard)));
    if made.desktop_sound.is_none() && made.microphone.is_none() {
        lines.push("It has no sound.".into());
    }
    lines.push("viewer_frame gives a picture of any moment in it. The file is deleted with this thread.".into());
    lines.join("\n")
}

impl Service {
    /// Handles `start_recording`. The answer comes once it records, or once
    /// it is known that it does not.
    pub(super) fn start_recording(
        &mut self,
        caller: RecordingCaller<'_>,
        arguments: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        let refused = |text: String| RequestOutcome {
            reply: Some(mcp_result(false, text, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        };
        let asked = match parse(arguments) {
            Ok(asked) => asked,
            Err(error) => return refused(error),
        };
        let thread = caller.thread;
        if self.recordings().has_work_for_thread(thread) {
            return refused("This thread already asks for a recording or makes one. stop_recording ends it.".into());
        }
        let (kind, target) = match &asked.target {
            Target::Window(id) => (SHARE_KIND_WINDOW, id),
            Target::Display(name) => (SHARE_KIND_DISPLAY, name),
        };
        let what = self
            .resolve_share_request_label(thread, kind, Some(target))
            .unwrap_or_else(|| target.clone());
        if self.recordings().person_ended_in(thread, caller.turn) {
            return refused(ENDED_BY_PERSON.into());
        }
        if let Err(error) = self.thread_recordings_folder(thread) {
            return refused(format!("The recording has nowhere to go: {error}."));
        }
        let Some(fulcrum) = self.thread_wayland_socket(thread, log) else {
            return refused("Recording is not available without Fulcrum.".into());
        };
        self.sync_fulcrum_wayland_generation();
        self.share_cards().turn_reached_fulcrum(thread);
        let recordings = self.recordings();
        let entry = Entry {
            thread: thread.to_owned(),
            turn: caller.turn,
            asked,
            places: Places {
                fulcrum,
                recorder: recordings.socket(),
            },
            what,
            call_id: format!("recording-{}", sys::random_hex(6)),
            stage: Stage::Asking,
            waiter: Some(recordings.waiter(caller.peer)),
            control: Arc::default(),
            saves_to: None,
            since: None,
            answered: None,
            ended: None,
        };
        if let Err(failed) = recordings.work(None, entry) {
            return refused(failed.1);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Handles `stop_recording`. The answer comes once the file is saved, or
    /// at once for a recording of the turn that ended by itself.
    pub(super) fn stop_recording(&mut self, peer: u64, thread: &str, turn: u64) -> RequestOutcome {
        let recordings = self.recordings();
        let waiter = recordings.waiter(peer);
        let reply = match recordings.of_thread(thread) {
            Some(entry) if !matches!(entry.stage, Stage::Recording) => {
                Some((false, "The recording has not begun yet.".to_owned()))
            }
            Some(entry) if entry.waiter.is_some() => Some((false, "It is being stopped already.".to_owned())),
            Some(entry) => {
                entry.waiter = Some(waiter);
                entry.control.stop();
                None
            }
            None => Some(
                recordings
                    .take_finished(thread, turn)
                    .map_or_else(|| (false, NOTHING_RUNS.to_owned()), |over| (over.ok, over.text)),
            ),
        };
        RequestOutcome {
            reply: reply.map(|(ok, text)| mcp_result(ok, text, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// The person said yes to a recording's share card, and the shell has
    /// shared it in Fulcrum, which decides again.
    pub(super) fn recording_share_answered(&mut self, request: &str, answer: &str) -> RequestOutcome {
        let mut broadcasts = Vec::new();
        self.share_cards().answer_under_way(request);
        if let Some((id, mut entry)) = self.recordings().take_with_card(request) {
            entry.stage = Stage::Asking;
            entry.answered = Some((request.to_owned(), answer.to_owned()));
            if let Err(failed) = self.recordings().work(Some(id), entry) {
                let (entry, error) = *failed;
                broadcasts.extend(self.settle_card(&entry));
                if let Some(waiter) = entry.waiter {
                    self.reply_later(reply(&waiter, false, error));
                }
            }
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts,
        }
    }

    /// Takes what the workers told, and lets go of what was called off or
    /// waited too long.
    pub(super) fn process_recordings(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        if let Some(past) = self.recordings().recovery_is_due() {
            effects.broadcasts.extend(self.recover_recordings(past, log));
        }
        self.recordings().drain_wake();
        while let Some((id, news)) = self.recordings().next_news() {
            let Some(entry) = self.recordings().take(id) else {
                continue;
            };
            match news {
                News::Recording(path) => effects.extend(self.recording_began(id, entry, path)),
                News::Done(outcome) => effects.extend(self.recording_over(id, entry, outcome)),
            }
        }
        let now = Instant::now();
        for id in self.recordings().ids() {
            let open_card = |service: &mut Self, card: &str| service.share_cards().waiting_share(card).is_some();
            let Some(mut entry) = self.recordings().take(id) else {
                continue;
            };
            let card = match &entry.stage {
                Stage::Card(card) => Some(card.clone()),
                _ => None,
            };
            if let Some(card) = card {
                let late = entry.ended.is_some() || entry.waiter.as_ref().is_none_or(|waiter| now >= waiter.until);
                if late {
                    effects
                        .broadcasts
                        .extend(self.withdraw_waiting_shares(|waiting| waiting.id == card, NO_ANSWER));
                }
                if !late && open_card(self, &card) {
                    self.recordings().keep(id, entry);
                }
                continue;
            }
            if let Some((_, why)) = &entry.ended
                && !matches!(entry.stage, Stage::Recording)
                && let Some(waiter) = entry.waiter.take()
            {
                effects.replies.push(reply(&waiter, false, why.clone()));
            }
            if entry.waiter.as_ref().is_some_and(|waiter| now >= waiter.until)
                && let Some(waiter) = entry.waiter.take()
            {
                let text = if matches!(entry.stage, Stage::Recording) {
                    "The recording is stopped and still being saved. Call stop_recording again for its file."
                } else {
                    entry.control.let_go();
                    NO_ANSWER
                };
                effects.replies.push(reply(&waiter, false, text.into()));
            }
            self.recordings().keep(id, entry);
        }
        effects
    }

    /// Tells of the answer to the recording's share card once the share is used
    /// or is not needed: the shell then takes back one for once.
    fn settle_card(&mut self, entry: &Entry) -> Option<Broadcast> {
        let (card, answer) = entry.answered.as_ref()?;
        let waiting = self.share_cards().take(card)?;
        Some(self.share_cards().answered(waiting, answer))
    }

    fn recording_act(
        &mut self,
        entry: &Entry,
        state: &ActState,
        title: &str,
        about: &ThreadRecording,
    ) -> Vec<Broadcast> {
        let detail = serde_json::to_string(about).unwrap_or_default();
        self.record().own_act(
            &entry.thread,
            entry.turn,
            None,
            OwnAct {
                call_id: &entry.call_id,
                kind: RECORDING_ACT,
                title,
                state,
                detail: Some(&detail),
            },
        )
    }

    fn recording_began(&mut self, id: u64, mut entry: Entry, path: String) -> Effects {
        entry.saves_to = Some(path);
        entry.stage = Stage::Recording;
        entry.since = u64::try_from(unix_now()).ok();
        let about = entry.about();
        let title = format!("Recording {}", entry.what);
        let mut broadcasts = self.recording_act(&entry, &ActState::Working, &title, &about);
        broadcasts.extend(self.settle_card(&entry));
        let sound = match (entry.asked.desktop_sound, entry.asked.microphone) {
            (false, false) => "without sound",
            (true, false) => "with what the desktop plays",
            (false, true) => "with the microphone",
            (true, true) => "with what the desktop plays and the microphone",
        };
        let text = format!(
            "Recording {} {sound}. It ends when you call stop_recording, after {} at the latest, or with this turn.",
            entry.what,
            clock(u64::from(entry.asked.seconds) * 1000),
        );
        let replies = entry
            .waiter
            .take()
            .map(|waiter| reply(&waiter, true, text))
            .into_iter()
            .collect();
        self.recordings().keep(id, entry);
        Effects { broadcasts, replies }
    }

    fn recording_over(&mut self, id: u64, mut entry: Entry, outcome: Outcome) -> Effects {
        let mut effects = Effects::default();
        let began = matches!(entry.stage, Stage::Recording);
        effects.broadcasts.extend(self.settle_card(&entry));
        let (ok, text) = match outcome {
            Outcome::NotShared { picture, desktop_sound } => {
                if entry.ended.is_none() && entry.answered.is_none() && entry.waiter.is_some() && self.has_surface() {
                    return self.ask_to_share_recording(id, entry, picture, desktop_sound);
                }
                (false, not_shared_text(&entry, picture, desktop_sound))
            }
            Outcome::Refused(text) => (false, text),
            Outcome::PersonStopped => {
                self.recordings().person_ended_one(&entry.thread, entry.turn);
                (false, ENDED_BY_PERSON.to_owned())
            }
            Outcome::Made(mut made) => {
                if let Some((ending, _)) = &entry.ended
                    && made.ending == Ending::Stopped
                {
                    made.ending = *ending;
                } else if made.ending == Ending::PersonStopped {
                    self.recordings().person_ended_one(&entry.thread, entry.turn);
                }
                let about = ThreadRecording {
                    path: Some(made.path.clone()),
                    length_ms: Some(made.length_ms),
                    ending: Some(made.ending),
                    desktop_sound: made.desktop_sound,
                    microphone: made.microphone,
                    ..entry.about()
                };
                let title = format!("Recorded {}", entry.what);
                effects
                    .broadcasts
                    .extend(self.recording_act(&entry, &ActState::Done, &title, &about));
                (true, made_text(&entry.what, &made))
            }
            Outcome::Discarded => {
                let about = ThreadRecording {
                    ending: Some(Ending::PersonStopped),
                    ..entry.about()
                };
                let title = format!("Discarded the recording of {}", entry.what);
                effects
                    .broadcasts
                    .extend(self.recording_act(&entry, &ActState::Done, &title, &about));
                self.recordings().person_ended_one(&entry.thread, entry.turn);
                (false, format!("There is no file. {ENDED_BY_PERSON}"))
            }
            Outcome::Lost { message, ending, file } => {
                let path = entry.saves_to.clone().filter(|_| file == Found::Saved);
                let about = ThreadRecording {
                    path: path.clone(),
                    ending: Some(ending.unwrap_or(Ending::Interrupted)),
                    ..entry.about()
                };
                let next_run_saves = ending.is_none() && file == Found::Unsaved;
                let (state, title) = match &path {
                    Some(_) => (ActState::Done, format!("Recorded {}", entry.what)),
                    None if next_run_saves => (ActState::Working, format!("Saving the recording of {}", entry.what)),
                    None => (ActState::Failed, format!("Lost the recording of {}", entry.what)),
                };
                effects
                    .broadcasts
                    .extend(self.recording_act(&entry, &state, &title, &about));
                if next_run_saves {
                    self.recordings().recover_from_now();
                }
                let by_person = if ending == Some(Ending::PersonStopped) {
                    self.recordings().person_ended_one(&entry.thread, entry.turn);
                    format!("\n{ENDED_BY_PERSON}")
                } else {
                    String::new()
                };
                let (ok, text) = match path {
                    Some(path) => (
                        true,
                        format!(
                            "{message} What was recorded of {} until then is saved. Its length and its sound are not known.\nFile: {path}",
                            entry.what
                        ),
                    ),
                    None if file == Found::Nothing => (false, format!("{message} There is no file.")),
                    None if next_run_saves => (
                        false,
                        format!(
                            "{message} What there is of it is still being saved, and is in this thread once it is."
                        ),
                    ),
                    None => (false, format!("{message} What there is of it is not saved yet.")),
                };
                (ok, text + &by_person)
            }
        };
        match entry.waiter.take() {
            Some(waiter) => effects.replies.push(reply(&waiter, ok, text)),
            None if began => {
                self.recordings()
                    .finished(entry.thread, entry.turn, Finished { ok, text });
            }
            None => {}
        }
        effects
    }

    /// Shows the person what the recording needs, in the Agent's surface.
    fn ask_to_share_recording(&mut self, id: u64, mut entry: Entry, picture: bool, desktop_sound: bool) -> Effects {
        let (kind, target) = match (&entry.asked.target, picture) {
            (Target::Window(id), true) => (SHARE_KIND_RECORD_WINDOW, id),
            (Target::Display(name), true) => (SHARE_KIND_RECORD_DISPLAY, name),
            (Target::Window(target) | Target::Display(target), false) => (SHARE_KIND_RECORD_SOUND, target),
        };
        let card = format!("sh-{}", sys::random_hex(6));
        let record = ShareRequestWire {
            id: card.clone(),
            kind: kind.to_owned(),
            target: Some(target.clone()),
            label: Some(entry.what.clone()),
            hears: Some(RecordingSound {
                desktop: entry.asked.desktop_sound,
                microphone: entry.asked.microphone,
            }),
            desktop_sound,
            state: ShareRequestState::Waiting,
            answer: None,
        };
        let peer = entry.waiter.as_ref().map_or(0, |waiter| waiter.peer);
        self.share_cards().hold(WaitingShare {
            id: card.clone(),
            peer_id: peer,
            thread_id: entry.thread.clone(),
            turn: entry.turn,
            subagent_id: None,
            kind: kind.to_owned(),
            target: Some(target.clone()),
            tool: mcp::TOOL_START_RECORDING.to_owned(),
            input_op: None,
            record: record.clone(),
            created_at: Instant::now(),
            resolving: false,
        });
        let message = share_request_event(&entry.thread, entry.turn, &record);
        let broadcast = Broadcast {
            thread_id: entry.thread.clone(),
            message,
        };
        entry.stage = Stage::Card(card);
        self.recordings().keep(id, entry);
        Effects {
            broadcasts: vec![broadcast],
            replies: Vec::new(),
        }
    }

    /// Has Lever look, in a while, for the files of recordings that ran when
    /// it last ended. With none it does not wake for them.
    pub fn follow_up_recordings(&mut self, log: &mut Log) {
        if !self.record().unfinished_acts(RECORDING_ACT, log).is_empty() {
            self.recordings().recover_later();
        }
    }

    /// Finds the files of recordings that ran when Lever or the recorder last
    /// ended, `past` after that. The recorder saves each. One that has a draft
    /// is looked for again, as long as the recorder may work on it.
    fn recover_recordings(&mut self, past: Duration, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let mut outstanding = false;
        for left in self.record().unfinished_acts(RECORDING_ACT, log) {
            if self.recordings().runs_as(&left.call_id) {
                continue;
            }
            let Ok(mut about) = serde_json::from_str::<ThreadRecording>(&left.detail) else {
                continue;
            };
            let found = about.saves_to.as_deref().map_or(Found::Nothing, look_for);
            if found == Found::Unsaved && past < SAVE_LIMIT {
                outstanding = true;
                continue;
            }
            about.ending.get_or_insert(Ending::Stopped);
            about.path = about.saves_to.clone().filter(|_| found == Found::Saved);
            let (state, title) = match &about.path {
                Some(_) => (ActState::Done, format!("Recorded {}", about.what)),
                None => (ActState::Failed, format!("Lost the recording of {}", about.what)),
            };
            let detail = serde_json::to_string(&about).unwrap_or_default();
            broadcasts.extend(self.record().own_act(
                &left.thread,
                left.turn,
                None,
                OwnAct {
                    call_id: &left.call_id,
                    kind: RECORDING_ACT,
                    title: &title,
                    state: &state,
                    detail: Some(&detail),
                },
            ));
        }
        if outstanding {
            self.recordings().recover_later();
        } else {
            self.recordings().recovery_is_over();
        }
        broadcasts
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_recorder_socket_for_test(&mut self, socket: PathBuf, tool_wait: Duration) {
        self.recordings().set_for_test(socket, tool_wait);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn recover_recordings_now_for_test(&mut self, past: Duration) {
        self.recordings().recover_now_for_test(past);
    }
}

fn not_shared_text(entry: &Entry, picture: bool, desktop_sound: bool) -> String {
    if entry.answered.is_some() {
        return "The share did not reach Fulcrum, so nothing was recorded. Try again.".into();
    }
    let what = match (picture, desktop_sound) {
        (true, true) => format!("{} and what the desktop plays are", entry.what),
        (true, false) => format!("{} is", entry.what),
        (false, _) => "What the desktop plays is".into(),
    };
    format!(
        "{what} not shared with this thread, and no Agent's surface is open to ask the person in. Ask them to open it, and try again."
    )
}

fn reply(waiter: &Waiter, ok: bool, text: String) -> PeerReply {
    PeerReply {
        peer_id: waiter.peer,
        message: mcp_result(ok, text, None),
        subscribe: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_recording_is_of_one_window_or_display_for_ten_minutes_at_most() {
        let asked = parse(&json!({ "window": "0x2a" })).unwrap();
        assert_eq!(asked.target, Target::Window("0x2a".into()));
        assert_eq!(
            (asked.desktop_sound, asked.microphone, asked.seconds),
            (false, false, 120),
            "it hears nothing and lasts two minutes unless it is asked to"
        );
        let asked = parse(&json!({ "display": "DP-1", "desktop_sound": true, "microphone": true, "seconds": 600 }));
        let asked = asked.unwrap();
        assert_eq!(asked.target, Target::Display("DP-1".into()));
        assert_eq!(
            (asked.desktop_sound, asked.microphone, asked.seconds),
            (true, true, 600)
        );
        for bad in [
            json!(null),
            json!({}),
            json!({ "window": "0x2a", "display": "DP-1" }),
            json!({ "window": "DP-1" }),
            json!({ "display": " " }),
            json!({ "display": "DP-1", "seconds": 0 }),
            json!({ "display": "DP-1", "seconds": 601 }),
            json!({ "display": "DP-1", "seconds": 1.5 }),
            json!({ "display": "DP-1", "microphone": "Desk" }),
            json!({ "display": "DP-1", "camera": true }),
            json!({ "display": "DP-1", "region": { "x": 0 } }),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_was_made_is_told_with_its_sources_as_they_were_heard() {
        let made = |desktop_sound, microphone, ending| Made {
            path: "/t/recording.mp4".into(),
            ending,
            length_ms: 42_900,
            bytes: 9,
            desktop_sound,
            microphone,
        };
        let heard = |heard_ms, silent, lost| Some(Heard { heard_ms, silent, lost });
        let text = made_text("Calculator", &made(None, None, Ending::Stopped));
        assert!(
            text.starts_with("Recorded Calculator for 0:42. It ended when you stopped it.\nFile: /t/recording.mp4\n")
        );
        assert!(text.contains("It has no sound."), "{text}");
        for (microphone, words) in [
            (heard(42_000, false, false), "Microphone: heard for 0:42."),
            (heard(12_000, false, true), "Microphone: heard for 0:12, and then lost."),
            (heard(42_000, true, false), "Microphone: recorded, and it was silent."),
            (heard(3_000, true, true), "Microphone: silent for 0:03, and then lost."),
            (
                heard(0, true, true),
                "Microphone: missing. Nothing of it is in the recording.",
            ),
        ] {
            let text = made_text(
                "Calculator",
                &made(heard(42_000, false, false), microphone, Ending::Locked),
            );
            assert!(text.contains(words), "{text}");
            assert!(text.contains("Desktop sound: heard for 0:42."), "{text}");
            assert!(text.contains("because the desktop locked"), "{text}");
        }
    }
}
