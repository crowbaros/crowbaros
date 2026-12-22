// SPDX-License-Identifier: MIT
//! The states of one recording, as the person's keys, the lock and the recorder move it.

use std::time::{Duration, Instant};

use crowbar_protocol::recorder::{Refusal, Request, Saved, Source, Stage, State, Target};

use super::Sight;

/// What is said when a request reaches no recorder.
const UNREACHABLE: &str = "Screen recording is unavailable. Try again.";
const SAVING: &str = "The last recording is still being saved.";
const UNREADABLE: &str = "The display could not be read. Try again.";
const DISCARDED: &str = "Recording moved to Trash";
const SAVED_FIRST: &str = "Saved. Too late to discard.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    /// The display is read for the picker.
    Preparing,
    Picking,
    Counting {
        /// The count is over, and the recording waits for the camera's first frame.
        over: bool,
    },
    /// A start is asked for and no frame is in yet.
    Starting {
        /// The ID of it, once the recorder has said so and takes a stop.
        accepted: Option<u64>,
    },
    Recording {
        /// When it would have begun with no pause.
        since: Instant,
        seconds: u64,
        run: Run,
    },
    Saving,
}

/// A recording that runs, as the recorder last told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) id: u64,
    pub(crate) paused: bool,
    pub(crate) desktop_sound: Source,
    pub(crate) microphone: Source,
}

impl Run {
    /// Whether the microphone hears the person now.
    pub(crate) fn listens(self) -> bool {
        self.microphone == Source::On && !self.paused
    }
}

/// How the camera fares that the shell holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watching {
    /// It is asked for or opens again, and gave no frame yet.
    Opening,
    /// The person sees themselves.
    On,
    /// It is let go of while the recording is paused.
    Resting,
    /// It gives nothing more until it is turned on again.
    Lost,
}

impl Watching {
    /// Whether the camera may be open.
    fn may_be_open(self) -> bool {
        matches!(self, Self::Opening | Self::On)
    }
}

/// A camera the shell asked for.
#[derive(Clone, Copy, Debug)]
struct Held {
    /// Which time a camera was asked for.
    turn: u64,
    fares: Watching,
}

/// What the person chose in the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chosen {
    pub(crate) target: Target,
    pub(crate) pointer: bool,
    pub(crate) desktop_sound: bool,
    pub(crate) microphone: bool,
    /// The camera they are to be seen with.
    pub(crate) camera: Option<String>,
}

/// Whether the person has asked for the end of the recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stop {
    #[default]
    No,
    /// Before the recorder said it had one to end.
    Wanted,
    /// For the recording with this ID, or for whichever there was.
    Sent(Option<u64>),
}

impl Stop {
    fn is_sent(self) -> bool {
        matches!(self, Self::Sent(_))
    }
}

/// One of the shell's own steps before a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    Preparation,
    Picker,
    Countdown,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
    /// Super+Print, or the command in the launcher.
    Toggle,
    /// The mark's Stop.
    Stop,
    /// The menu's Discard.
    Discard,
    /// The menu's Pause, or Resume.
    Pause(bool),
    /// The menu's microphone switch.
    Microphone(bool),
    /// The menu's camera switch: the camera to turn on, or none.
    Camera(Option<String>),
    /// What the camera does that was asked for with this turn.
    Seen(u64, Sight),
    /// The picker is open.
    Opened,
    /// The display could not be read for the picker.
    Unreadable,
    /// The person took what to record.
    Chose(Chosen),
    /// The countdown is over.
    CountedDown,
    /// The recording is to begin whether or not the camera gave a frame: the person skipped the
    /// countdown, or it waited long enough.
    Begin,
    /// The person cancelled a step, or its window went away.
    Gone(Layer),
    Lock(bool),
    /// The recorder says what it is doing.
    Heard(State),
    /// The recorder is not there to say.
    Lost,
    Started,
    /// The recording is in the Trash.
    Discarded,
    /// The recording to discard had its file first.
    SavedFirst(Saved),
    /// A request was refused, or reached no recorder.
    Refused(Asked, Option<(Refusal, String)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    Start,
    /// To end the recording, by Stop or Discard.
    Stop,
    /// Something of the recording that goes on.
    Change,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Effect {
    /// Read the display and open the picker.
    Pick,
    /// Close the picker or the countdown.
    Close,
    CountDown,
    /// Hold a camera, in place of any other. The person sees that it is on from here on.
    Watch(u64, String, Stage),
    /// Let go of the camera of this turn. [`Sight::Closed`] says once it is.
    Unwatch(u64),
    Send(Request),
    Say(String),
    /// Say something of a recording that has its file, once the desktop is unlocked.
    SayOf(Saved, String),
}

/// What the mark says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// The camera is on, and the recording has not begun.
    Ready,
    Starting,
    /// How many whole seconds are recorded.
    Recording(u64),
    Saving,
}

impl Mark {
    pub(crate) fn can_stop(self) -> bool {
        !matches!(self, Self::Saving | Self::Ready)
    }
}

#[cfg_attr(test, derive(Clone))]
#[derive(Debug, Default)]
pub(crate) struct Flow {
    phase: Phase,
    stop: Stop,
    /// Whether a start of ours has no answer yet.
    asked: bool,
    /// Whether the person stopped that start, whose refusal is then no news to them.
    withdrawn: bool,
    chosen: Option<Chosen>,
    /// The camera that is held. Nobody else can turn one on.
    camera: Option<Held>,
    turns: u64,
    /// The turns of cameras let go of that may still be open. The recorder may open one that rested
    /// just before it hears so.
    closing: Vec<u64>,
    locked: bool,
}

impl Flow {
    pub(crate) fn mark(&self) -> Option<Mark> {
        match self.phase {
            Phase::Idle | Phase::Preparing | Phase::Picking | Phase::Counting { .. } => {
                self.watches().then_some(Mark::Ready)
            }
            Phase::Saving => Some(Mark::Saving),
            Phase::Starting { .. } | Phase::Recording { .. } if self.stop != Stop::No => Some(Mark::Saving),
            Phase::Starting { .. } => Some(Mark::Starting),
            Phase::Recording { seconds, .. } => Some(Mark::Recording(seconds)),
        }
    }

    /// Whether the recorder has a recording, or was asked for one.
    fn has_one(&self) -> bool {
        matches!(
            self.phase,
            Phase::Starting { .. } | Phase::Recording { .. } | Phase::Saving
        )
    }

    /// The recording there is, unless it is ending.
    pub(crate) fn run(&self) -> Option<Run> {
        match self.phase {
            Phase::Recording { run, .. } if self.stop == Stop::No => Some(run),
            _ => None,
        }
    }

    /// Whether the microphone hears the person, also while the recording ends.
    pub(crate) fn listens(&self) -> bool {
        matches!(self.phase, Phase::Recording { run, .. } if run.listens())
    }

    pub(crate) fn camera(&self) -> Option<Watching> {
        self.camera.map(|held| held.fares)
    }

    /// Whether the sign of the camera is up. It is from before one is opened until after it is
    /// closed, as [`crowbar_protocol::recorder::Seen`] says.
    pub(crate) fn watches(&self) -> bool {
        !self.closing.is_empty() || self.camera.is_some_and(|held| held.fares.may_be_open())
    }

    /// Whether the countdown is over and waits for the camera.
    pub(crate) fn waits_for_the_camera(&self) -> bool {
        self.phase == Phase::Counting { over: true }
    }

    /// Whether the mark shows the camera beside another sign.
    pub(crate) fn has_both_signs(&self) -> bool {
        self.watches() && (self.listens() || self.run().is_some_and(|run| run.paused))
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.locked
    }

    /// Whether [`Input::Toggle`] ends a recording.
    pub(crate) fn stops(&self) -> bool {
        self.mark().is_some_and(Mark::can_stop)
    }

    pub(crate) fn waits_for(&self, layer: Layer) -> bool {
        match layer {
            Layer::Preparation => self.phase == Phase::Preparing,
            Layer::Picker => self.phase == Phase::Picking,
            Layer::Countdown => matches!(self.phase, Phase::Counting { .. }),
        }
    }

    /// How long until the mark's time changes.
    pub(crate) fn next_second(&self, now: Instant) -> Option<Duration> {
        let Phase::Recording {
            since,
            run: Run { paused: false, .. },
            ..
        } = self.phase
        else {
            return None;
        };
        let past = now.saturating_duration_since(since).subsec_nanos();
        Some(Duration::from_nanos(u64::from(1_000_000_000 - past)))
    }

    /// Counts the whole seconds recorded by `now`. True if the mark says another time.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        let Phase::Recording {
            since,
            seconds,
            run: Run { paused: false, .. },
        } = &mut self.phase
        else {
            return false;
        };
        let passed = now.saturating_duration_since(*since).as_secs();
        std::mem::replace(seconds, passed) != passed
    }

    pub(crate) fn step(&mut self, input: Input, now: Instant) -> Vec<Effect> {
        match input {
            Input::Lock(locked) => {
                self.locked = locked;
                if !locked {
                    return Vec::new();
                }
                let mut effects = self.abandon();
                effects.extend(self.unwatch());
                effects
            }
            Input::Heard(state) => self.heard(state, now),
            Input::Lost => {
                self.stop = Stop::No;
                if !self.has_one() {
                    return Vec::new();
                }
                self.phase = Phase::Idle;
                self.unwatch()
            }
            Input::Started => {
                self.asked = false;
                Vec::new()
            }
            Input::Discarded => self.say(DISCARDED),
            Input::SavedFirst(saved) => {
                self.not_ended();
                vec![Effect::SayOf(saved, SAVED_FIRST.to_owned())]
            }
            Input::Seen(turn, sight) => self.seen(turn, sight),
            Input::Refused(asked, why) => self.refused(asked, why),
            _ if self.locked => Vec::new(),
            Input::Toggle if self.phase == Phase::Idle => {
                self.phase = Phase::Preparing;
                self.stop = Stop::No;
                vec![Effect::Pick]
            }
            Input::Toggle if matches!(self.phase, Phase::Picking | Phase::Counting { .. }) => self.abandon(),
            Input::Toggle if self.mark() == Some(Mark::Saving) => self.say(SAVING),
            Input::Toggle | Input::Stop => self.stop(),
            Input::Discard => self.run().map_or_else(Vec::new, |run| {
                self.stop = Stop::Sent(Some(run.id));
                vec![Effect::Send(Request::Discard { id: Some(run.id) })]
            }),
            Input::Pause(pause) => self.change(|run| {
                let id = Some(run.id);
                (run.paused != pause).then_some(if pause {
                    Request::Pause { id }
                } else {
                    Request::Resume { id }
                })
            }),
            Input::Microphone(on) => self.change(|run| Some(Request::Microphone { id: Some(run.id), on })),
            Input::Camera(camera) => match (camera, self.run()) {
                (None, _) => {
                    let mut effects = self.unwatch();
                    effects.extend(self.wait_no_more());
                    effects
                }
                (Some(camera), Some(run)) => self.watch(camera, Stage::During { id: run.id }),
                (Some(_), None) => Vec::new(),
            },
            Input::Opened if self.phase == Phase::Preparing => {
                self.phase = Phase::Picking;
                Vec::new()
            }
            Input::Unreadable if self.phase == Phase::Preparing => {
                self.phase = Phase::Idle;
                self.say(UNREADABLE)
            }
            Input::Chose(chosen) if self.phase == Phase::Picking => {
                self.phase = Phase::Counting { over: false };
                let mut effects = vec![Effect::Close];
                if let Some(camera) = chosen.camera.clone() {
                    let (target, pointer) = (chosen.target.clone(), chosen.pointer);
                    effects.extend(self.watch(camera, Stage::Before { target, pointer }));
                }
                effects.push(Effect::CountDown);
                self.chosen = Some(chosen);
                effects
            }
            Input::CountedDown if self.camera() == Some(Watching::Opening) => {
                if let Phase::Counting { over } = &mut self.phase {
                    *over = true;
                }
                Vec::new()
            }
            Input::CountedDown | Input::Begin => self.begin(),
            Input::Gone(layer) if self.waits_for(layer) => self.abandon(),
            Input::Opened | Input::Unreadable | Input::Chose(..) | Input::Gone(_) => Vec::new(),
        }
    }

    /// Asks for the recording the person chose, once its countdown is over.
    fn begin(&mut self) -> Vec<Effect> {
        if !self.waits_for(Layer::Countdown) {
            return Vec::new();
        }
        self.phase = Phase::Idle;
        let mut effects = vec![Effect::Close];
        if let Some(Chosen {
            target,
            pointer,
            desktop_sound,
            microphone,
            camera: _,
        }) = self.chosen.take()
        {
            self.phase = Phase::Starting { accepted: None };
            self.asked = true;
            self.withdrawn = false;
            effects.push(Effect::Send(Request::Start {
                target,
                pointer,
                desktop_sound,
                microphone,
            }));
        }
        effects
    }

    /// Asks for something of the recording that runs.
    fn change(&self, request: impl FnOnce(Run) -> Option<Request>) -> Vec<Effect> {
        self.run().and_then(request).map(Effect::Send).into_iter().collect()
    }

    fn abandon(&mut self) -> Vec<Effect> {
        let counted = self.waits_for(Layer::Countdown);
        if !counted && !matches!(self.phase, Phase::Preparing | Phase::Picking) {
            return Vec::new();
        }
        self.phase = Phase::Idle;
        let mut effects = vec![Effect::Close];
        if counted {
            effects.extend(self.unwatch());
        }
        effects
    }

    fn watch(&mut self, camera: String, stage: Stage) -> Vec<Effect> {
        let mut effects = self.unwatch();
        self.turns += 1;
        self.camera = Some(Held {
            turn: self.turns,
            fares: Watching::Opening,
        });
        effects.push(Effect::Watch(self.turns, camera, stage));
        effects
    }

    fn unwatch(&mut self) -> Vec<Effect> {
        let Some(Held { turn, fares }) = self.camera.take() else {
            return Vec::new();
        };
        if fares.may_be_open() {
            self.closing.push(turn);
        }
        vec![Effect::Unwatch(turn)]
    }

    /// What the camera does that was asked for with `turn`.
    fn seen(&mut self, turn: u64, sight: Sight) -> Vec<Effect> {
        if matches!(sight, Sight::Closed(_)) {
            self.closing.retain(|closing| *closing != turn);
        }
        let Some(held) = self.camera.as_mut().filter(|held| held.turn == turn) else {
            if matches!(sight, Sight::Opening(_)) && !self.closing.contains(&turn) {
                self.closing.push(turn);
            }
            return Vec::new();
        };
        held.fares = match sight {
            Sight::Opening(_) => Watching::Opening,
            Sight::Frame if held.fares != Watching::Lost => Watching::On,
            Sight::Resting if held.fares != Watching::Lost => Watching::Resting,
            Sight::Frame | Sight::Resting | Sight::Lost | Sight::Closed(_) => Watching::Lost,
        };
        let mut effects = Vec::new();
        if let Sight::Closed(why) = sight {
            let why = why.filter(|(refusal, _)| *refusal != Refusal::NotRecording);
            let gone = why.as_ref().is_none_or(|(refusal, _)| *refusal == Refusal::NoTarget);
            if gone || self.run().is_none() {
                effects = self.unwatch();
            }
            if let Some((_, message)) = why {
                effects.extend(self.say(&message));
            }
        }
        effects.extend(self.wait_no_more());
        effects
    }

    /// Begins a recording that waited for a camera which opens no more.
    fn wait_no_more(&mut self) -> Vec<Effect> {
        if self.waits_for_the_camera() && self.camera() != Some(Watching::Opening) {
            return self.begin();
        }
        Vec::new()
    }

    fn stop(&mut self) -> Vec<Effect> {
        if !self.stops() {
            return Vec::new();
        }
        self.withdrawn = self.asked;
        self.stop = Stop::Wanted;
        self.send_stop()
    }

    /// Sends the stop the person wants, once the recorder has said it has something to end.
    fn send_stop(&mut self) -> Vec<Effect> {
        let id = match self.phase {
            Phase::Starting { accepted } => accepted,
            Phase::Recording { run, .. } => Some(run.id),
            _ => None,
        };
        if self.stop != Stop::Wanted || id.is_none() {
            return Vec::new();
        }
        self.stop = Stop::Sent(id);
        vec![Effect::Send(Request::Stop { id })]
    }

    fn heard(&mut self, state: State, now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        if state != State::Idle {
            effects = self.abandon();
        }

        let waits = self.asked && self.stop == Stop::Wanted;
        let still_ending = match (self.stop, &state) {
            (Stop::Sent(None), State::Starting { .. } | State::Recording { .. }) => true,
            (Stop::Sent(Some(ending)), State::Starting { id, .. } | State::Recording { id, .. }) => ending == *id,
            _ => false,
        };
        let over = self.stop.is_sent() && !still_ending || matches!(state, State::Idle | State::Saving);
        if !waits && over {
            self.stop = Stop::No;
        }
        match state {
            State::Idle => {
                if let (Phase::Starting { accepted }, true) = (&mut self.phase, self.asked) {
                    *accepted = None;
                } else if self.has_one() {
                    self.phase = Phase::Idle;
                }
            }
            State::Starting { id, .. } => self.phase = Phase::Starting { accepted: Some(id) },
            State::Recording {
                id,
                elapsed_ms,
                paused,
                desktop_sound,
                microphone,
                ..
            } => {
                let elapsed = Duration::from_millis(elapsed_ms);
                self.phase = Phase::Recording {
                    since: now.checked_sub(elapsed).unwrap_or(now),
                    seconds: elapsed.as_secs(),
                    run: Run {
                        id,
                        paused,
                        desktop_sound,
                        microphone,
                    },
                };
            }
            State::Saving => self.phase = Phase::Saving,
        }
        if matches!(self.phase, Phase::Idle | Phase::Saving) {
            effects.extend(self.unwatch());
        }
        effects.extend(self.send_stop());
        effects
    }

    /// Lets the person ask for the end again, once what was sent did not bring it.
    fn not_ended(&mut self) {
        if self.stop.is_sent() {
            self.stop = Stop::No;
        }
    }

    fn refused(&mut self, asked: Asked, why: Option<(Refusal, String)>) -> Vec<Effect> {
        if asked != Asked::Start {
            if asked == Asked::Stop {
                self.not_ended();
            }
            return match why {
                Some((Refusal::NotRecording, _)) => Vec::new(),
                Some((_, message)) => self.say(&message),
                None => self.say(UNREACHABLE),
            };
        }
        self.asked = false;
        let mut effects = Vec::new();
        if matches!(self.phase, Phase::Starting { .. }) {
            self.phase = Phase::Idle;
            effects = self.unwatch();
        }
        if self.stop == Stop::Wanted {
            self.stop = Stop::No;
            if why.is_none() {
                self.stop = Stop::Sent(None);
                effects.push(Effect::Send(Request::Stop { id: None }));
                return effects;
            }
        }
        if std::mem::take(&mut self.withdrawn) {
            return effects;
        }
        let message = why.map_or_else(|| UNREACHABLE.to_owned(), |(_, message)| message);
        effects.extend(self.say(&message));
        effects
    }

    fn say(&self, message: &str) -> Vec<Effect> {
        if self.locked {
            return Vec::new();
        }
        vec![Effect::Say(message.to_owned())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn display() -> Target {
        Target::Display { output: "DP-1".into() }
    }

    fn told(elapsed_ms: u64, paused: bool, microphone: Source) -> Input {
        Input::Heard(State::Recording {
            id: 1,
            target: display(),
            elapsed_ms,
            paused,
            desktop_sound: Source::On,
            microphone,
            camera: Source::Off,
        })
    }

    fn recording(elapsed_ms: u64) -> Input {
        told(elapsed_ms, false, Source::Off)
    }

    fn starting() -> Input {
        Input::Heard(State::Starting {
            id: 1,
            target: display(),
        })
    }

    fn saved() -> Saved {
        Saved {
            path: "/a.mp4".into(),
            bytes: 7,
            ending: crowbar_protocol::recorder::Ending::WindowClosed,
        }
    }

    fn chosen(target: Target, pointer: bool) -> Chosen {
        Chosen {
            target,
            pointer,
            desktop_sound: true,
            microphone: false,
            camera: None,
        }
    }

    fn inputs() -> impl Strategy<Value = Input> {
        let refused = (
            prop::sample::select(vec![Asked::Start, Asked::Stop, Asked::Change]),
            prop::option::of(
                prop::sample::select(vec![Refusal::NotRecording, Refusal::Locked, Refusal::Unavailable])
                    .prop_map(|refusal| (refusal, "Why not.".to_owned())),
            ),
        );
        prop_oneof![
            4 => Just(Input::Toggle),
            1 => Just(Input::Stop),
            3 => Just(Input::Opened),
            1 => Just(Input::Unreadable),
            3 => (0u8..9, any::<bool>()).prop_map(|(at, pointer)| {
                let camera = (at % 2 == 0).then(|| "a camera".to_owned());
                Input::Chose(Chosen { camera, ..chosen(Target::Window { id: format!("0x{at}") }, pointer) })
            }),
            3 => prop::sample::select(vec![
                Sight::Opening(1),
                Sight::Frame,
                Sight::Resting,
                Sight::Lost,
                Sight::Closed(None),
                Sight::Closed(Some((Refusal::NoTarget, "Why not.".to_owned()))),
            ]).prop_flat_map(|sight| (0u64..3).prop_map(move |ago| Input::Seen(ago, sight.clone()))),
            2 => any::<bool>().prop_map(|on| Input::Camera(on.then(|| "another".to_owned()))),
            3 => Just(Input::CountedDown),
            1 => Just(Input::Begin),
            1 => prop::sample::select(vec![Layer::Preparation, Layer::Picker, Layer::Countdown]).prop_map(Input::Gone),
            1 => any::<bool>().prop_map(Input::Lock),
            1 => Just(Input::Heard(State::Idle)),
            1 => Just(starting()),
            1 => (0u64..9000).prop_map(recording),
            1 => (0u64..9000, prop::sample::select(vec![Source::Off, Source::On, Source::Lost]))
                .prop_map(|(elapsed, microphone)| told(elapsed, true, microphone)),
            1 => Just(Input::Discard),
            1 => any::<bool>().prop_map(Input::Pause),
            1 => any::<bool>().prop_map(Input::Microphone),
            1 => Just(Input::Heard(State::Saving)),
            1 => Just(Input::Lost),
            1 => Just(Input::Started),
            1 => refused.prop_map(|(asked, why)| Input::Refused(asked, why)),
            1 => Just(Input::SavedFirst(saved())),
        ]
    }

    /// Orders in which most of what is told comes to a start the shell asked for.
    fn told_of_starts() -> impl Strategy<Value = Vec<Input>> {
        let start = vec![
            Input::Lock(false),
            Input::Heard(State::Idle),
            Input::Toggle,
            Input::Opened,
            Input::Chose(chosen(display(), true)),
            Input::CountedDown,
        ];
        let refused = Some((Refusal::Unavailable, "Why not.".to_owned()));
        let answers = prop::sample::select(vec![
            Input::Stop,
            Input::Started,
            Input::Lost,
            Input::Heard(State::Idle),
            starting(),
            recording(0),
            Input::Refused(Asked::Start, None),
            Input::Refused(Asked::Start, refused.clone()),
            Input::Refused(Asked::Stop, refused),
        ]);
        let part = prop_oneof![
            1 => Just(start),
            4 => answers.prop_map(|input| vec![input]),
            1 => inputs().prop_map(|input| vec![input]),
        ];
        prop::collection::vec(part, 1..40).prop_map(|parts| parts.concat())
    }

    fn requests(effects: &[Effect]) -> Vec<&Request> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Send(request) => Some(request),
                _ => None,
            })
            .collect()
    }

    /// The windows a flow's effects leave open, and what it was told.
    #[derive(Default)]
    struct Desktop {
        open: Option<Layer>,
        locked: bool,
        chosen: Option<Chosen>,
        unanswered: bool,
        stops: usize,
        changes: usize,
        /// The recorder was last heard recording, and no stop was sent since.
        recording: bool,
        /// A stop or a discard was sent, and the recording goes on.
        ending: bool,
        /// The turn of the camera that is held.
        watching: Option<u64>,
        turns: u64,
    }

    impl Desktop {
        /// What a camera says is of one of the last that were asked for.
        fn meant(&self, input: Input) -> Input {
            match input {
                Input::Seen(ago, sight) => Input::Seen(self.turns.saturating_sub(ago), sight),
                other => other,
            }
        }

        /// An answer comes only to what was asked.
        fn can_be_told(&self, input: &Input) -> bool {
            match input {
                Input::Started | Input::Refused(Asked::Start, _) => self.unanswered,
                Input::Refused(Asked::Stop, _) | Input::SavedFirst(_) => self.stops > 0,
                Input::Refused(Asked::Change, _) => self.changes > 0,
                _ => true,
            }
        }

        fn follow(&mut self, flow: &Flow, input: &Input, effects: &[Effect]) {
            let before = self.open;
            for effect in effects {
                match effect {
                    Effect::Pick => assert_eq!(self.open.replace(Layer::Preparation), None),
                    Effect::CountDown => {
                        assert_eq!(self.open.replace(Layer::Countdown), None);
                        assert_eq!(
                            effects.last(),
                            Some(effect),
                            "a camera is turned on after a countdown that may fail"
                        );
                    }
                    Effect::Close => assert!(self.open.take().is_some()),
                    Effect::Watch(turn, camera, stage) => {
                        let wanted = match (input, stage) {
                            (Input::Chose(chosen), Stage::Before { target, pointer }) => {
                                assert_eq!((target, *pointer), (&chosen.target, chosen.pointer));
                                &chosen.camera
                            }
                            (Input::Camera(camera), Stage::During { id: 1 }) => camera,
                            other => panic!("{other:?}"),
                        };
                        assert_eq!(wanted.as_ref(), Some(camera));
                        assert!(*turn > self.turns, "a turn is given twice");
                        self.turns = *turn;
                        assert_eq!(self.watching.replace(*turn), None);
                    }
                    Effect::Unwatch(turn) => assert_eq!(self.watching.take(), Some(*turn)),
                    Effect::Send(_) | Effect::Say(_) | Effect::SayOf(..) => {}
                }
            }
            match input {
                Input::Lock(locked) => self.locked = *locked,
                Input::Opened if self.open == Some(Layer::Preparation) => self.open = Some(Layer::Picker),
                Input::Unreadable if self.open == Some(Layer::Preparation) => self.open = None,
                Input::Chose(chosen) if before == Some(Layer::Picker) => self.chosen = Some(chosen.clone()),
                Input::Started | Input::Refused(Asked::Start, _) => self.unanswered = false,
                Input::Refused(Asked::Stop, _) | Input::SavedFirst(_) => self.stops -= 1,
                Input::Refused(Asked::Change, _) => self.changes -= 1,
                _ => {}
            }
            for layer in [Layer::Preparation, Layer::Picker, Layer::Countdown] {
                assert_eq!(flow.waits_for(layer), self.open == Some(layer), "{layer:?}");
            }
            assert!(self.open.is_none() || matches!(flow.mark(), None | Some(Mark::Ready)));
            assert_eq!(flow.camera().is_some(), self.watching.is_some());
            assert!(!flow.waits_for_the_camera() || flow.camera() == Some(Watching::Opening));
            assert!(
                !flow.watches() || flow.mark().is_some(),
                "a camera is on with no sign of it"
            );
            assert!(
                self.watching.is_none() || !flow.is_locked(),
                "a camera is held behind the lock screen"
            );
            assert_eq!(flow.is_locked(), self.locked);
            if self.locked {
                assert_eq!(self.open, None);
                assert!(!effects.iter().any(|effect| matches!(
                    effect,
                    Effect::Pick | Effect::CountDown | Effect::Say(_) | Effect::Send(Request::Start { .. })
                )));
            }
            match input {
                Input::Heard(state) => {
                    self.ending &= matches!(state, State::Recording { .. } | State::Starting { .. });
                    self.recording = matches!(state, State::Recording { .. }) && !self.ending;
                }
                Input::Lost => (self.recording, self.ending) = (false, false),
                Input::Refused(Asked::Stop, _) | Input::SavedFirst(_) => self.ending = false,
                _ => {}
            }
            for request in requests(effects) {
                match request {
                    Request::Start {
                        target,
                        pointer,
                        desktop_sound,
                        microphone,
                    } => {
                        assert_eq!(before, Some(Layer::Countdown));
                        assert!(
                            matches!(
                                input,
                                Input::CountedDown | Input::Begin | Input::Seen(..) | Input::Camera(None)
                            ),
                            "{input:?}"
                        );
                        let asked = Chosen {
                            target: target.clone(),
                            pointer: *pointer,
                            desktop_sound: *desktop_sound,
                            microphone: *microphone,
                            camera: self.chosen.as_ref().and_then(|chosen| chosen.camera.clone()),
                        };
                        assert_eq!(self.chosen, Some(asked));
                        self.unanswered = true;
                    }
                    Request::Pause { id } | Request::Resume { id } | Request::Microphone { id, .. } => {
                        assert!(*id == Some(1) && flow.run().is_some() && !self.locked);
                        self.changes += 1;
                    }
                    Request::Stop { .. } | Request::Discard { id: Some(1) } => {
                        assert!(!flow.stops() && flow.run().is_none());
                        (self.recording, self.ending) = (false, true);
                        self.stops += 1;
                    }
                    other => panic!("{other:?}"),
                }
            }
            let marks_a_recording = flow.mark().is_some_and(|mark| mark != Mark::Ready);
            match input {
                Input::Heard(State::Idle) if !self.unanswered => assert!(!marks_a_recording),
                Input::Heard(State::Starting { .. } | State::Recording { .. } | State::Saving) => {
                    assert!(flow.mark().is_some());
                }
                Input::Lost => assert!(!marks_a_recording),
                _ => {}
            }
        }
    }

    /// The person's one press of Stop, until it is sent or has nothing left to end.
    #[derive(Default)]
    struct Press {
        waits: bool,
        /// The recorder said it was starting or recording, on this connection and since the last
        /// start of ours.
        has_one: bool,
        unanswered: bool,
        withdrawn: bool,
    }

    impl Press {
        /// How many stops `input` must send.
        fn owes(&mut self, input: &Input, ends: bool, effects: &[Effect]) -> usize {
            if ends {
                self.withdrawn = self.unanswered;
                self.waits = !self.has_one;
                return usize::from(self.has_one);
            }
            match input {
                Input::Heard(State::Starting { .. } | State::Recording { .. }) => {
                    self.has_one = true;
                    usize::from(std::mem::take(&mut self.waits))
                }
                Input::Heard(State::Idle | State::Saving) => {
                    self.has_one = false;
                    self.waits &= self.unanswered;
                    0
                }
                Input::Lost => {
                    (self.has_one, self.waits) = (false, false);
                    0
                }
                Input::Started => {
                    self.unanswered = false;
                    0
                }
                Input::Refused(Asked::Start, why) => {
                    self.unanswered = false;
                    usize::from(std::mem::take(&mut self.waits) && why.is_none())
                }
                _ => {
                    if effects.contains(&Effect::Pick) {
                        self.waits = false;
                    }
                    if requests(effects)
                        .iter()
                        .any(|request| matches!(request, Request::Start { .. }))
                    {
                        (self.unanswered, self.withdrawn, self.has_one) = (true, false, false);
                    }
                    0
                }
            }
        }
    }

    proptest! {
        #[test]
        fn each_press_of_stop_ends_the_recording_it_was_pressed_for_and_no_other(
            told in told_of_starts(),
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            let mut desktop = Desktop::default();
            let mut press = Press::default();
            for input in told {
                if !desktop.can_be_told(&input) {
                    continue;
                }
                if matches!(input, Input::Discard | Input::Seen(..)) {
                    continue;
                }
                let ends = matches!(input, Input::Toggle | Input::Stop) && flow.stops() && !flow.is_locked();
                let effects = flow.step(input.clone(), now);
                desktop.follow(&flow, &input, &effects);
                let owed = press.owes(&input, ends, &effects);
                let sent = requests(&effects).into_iter().filter(|request| matches!(request, Request::Stop { .. })).count();
                prop_assert_eq!(sent, owed, "{:?}", input);
                if let Input::Refused(asked, why) = &input {
                    let quiet = match asked {
                        Asked::Start => press.withdrawn,
                        Asked::Stop | Asked::Change => matches!(why, Some((Refusal::NotRecording, _))),
                    };
                    let said = effects.iter().filter(|effect| matches!(effect, Effect::Say(_))).count();
                    prop_assert_eq!(said, usize::from(!quiet && !flow.is_locked()), "{:?}", input);
                }
            }
        }

        #[test]
        fn every_order_of_keys_locks_and_answers_keeps_one_recording(
            told in prop::collection::vec(inputs(), 1..60),
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            let mut desktop = Desktop::default();
            for input in told {
                if !desktop.can_be_told(&input) {
                    continue;
                }
                let input = desktop.meant(input);
                let effects = flow.step(input.clone(), now);
                desktop.follow(&flow, &input, &effects);

                if let Input::SavedFirst(saved) = &input {
                    let said = vec![Effect::SayOf(saved.clone(), SAVED_FIRST.to_owned())];
                    prop_assert_eq!(effects, said);
                }
                let mark = flow.mark();
                if desktop.recording {
                    prop_assert!(matches!(mark, Some(Mark::Recording(_))), "{mark:?}");
                }
                let mut pressed = flow.clone();
                let effects = pressed.step(Input::Toggle, now);
                if desktop.locked {
                    prop_assert_eq!(effects, vec![]);
                } else if flow.stops() {
                    let sent = requests(&effects).len();
                    prop_assert_eq!(pressed.mark(), Some(Mark::Saving));
                    let begun = if sent == 0 { recording(0) } else { Input::Toggle };
                    let later = [Input::Toggle, begun, Input::Toggle, Input::Stop].map(|input| {
                        requests(&pressed.step(input, now)).len()
                    });
                    prop_assert_eq!(sent + later.iter().sum::<usize>(), 1);
                } else if mark == Some(Mark::Saving) {
                    prop_assert_eq!(effects, vec![Effect::Say(SAVING.to_owned())]);
                    prop_assert_eq!(pressed.mark(), mark);
                } else {
                    match desktop.open {
                        None if matches!(mark, None | Some(Mark::Ready)) => prop_assert_eq!(effects, vec![Effect::Pick]),
                        Some(Layer::Picker | Layer::Countdown) => {
                            let unwatch = desktop.watching.map(Effect::Unwatch);
                            prop_assert_eq!(effects, [Effect::Close].into_iter().chain(unwatch).collect::<Vec<_>>());
                            prop_assert_eq!(pressed.step(Input::Toggle, now), vec![Effect::Pick]);
                        }
                        _ => prop_assert_eq!(effects, vec![]),
                    }
                }
            }
        }

        #[test]
        fn a_paused_recording_stands_still_and_is_asked_only_for_what_it_is_not(
            elapsed in 0u64..20_000_000, later in 0u64..20_000_000, pause in any::<bool>(),
        ) {
            let start = Instant::now();
            let mut flow = Flow::default();
            flow.step(told(elapsed, true, Source::On), start);
            let now = start + Duration::from_millis(later);
            prop_assert!(!flow.tick(now) && flow.next_second(now).is_none());
            prop_assert_eq!(flow.mark(), Some(Mark::Recording(elapsed / 1000)));
            prop_assert!(!flow.listens());
            let mut heard = Flow::default();
            heard.step(told(elapsed, false, Source::On), start);
            heard.step(Input::Stop, start);
            prop_assert!(heard.listens(), "it hears until the recorder says otherwise");
            heard.step(Input::Heard(State::Saving), start);
            prop_assert!(!heard.listens());
            let asked = flow.step(Input::Pause(pause), now);
            let resume = vec![Effect::Send(Request::Resume { id: Some(1) })];
            prop_assert_eq!(asked, if pause { vec![] } else { resume });
            let ended = flow.step(Input::Discard, now);
            prop_assert_eq!(ended, vec![Effect::Send(Request::Discard { id: Some(1) })]);
            prop_assert_eq!(flow.mark(), Some(Mark::Saving));
            prop_assert_eq!(flow.step(Input::Stop, now), vec![]);
            prop_assert_eq!(flow.step(Input::Pause(false), now), vec![]);
        }

        #[test]
        fn a_lock_lets_go_of_the_camera_whatever_the_recording_does(
            paused in any::<bool>(), seen in prop::option::of(prop::sample::select(vec![Sight::Frame, Sight::Resting, Sight::Lost])),
            stops in any::<bool>(),
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            flow.step(told(0, paused, Source::On), now);
            flow.step(Input::Camera(Some("a".into())), now);
            if let Some(sight) = seen {
                flow.step(Input::Seen(1, sight), now);
            }
            if stops {
                flow.step(Input::Stop, now);
            }
            let open = flow.watches();
            prop_assert_eq!(flow.step(Input::Lock(true), now), vec![Effect::Unwatch(1)]);
            prop_assert_eq!((flow.camera(), flow.watches()), (None, open));
            flow.step(Input::Seen(1, Sight::Closed(None)), now);
            prop_assert!(!flow.watches());
            prop_assert_eq!(flow.step(Input::Camera(Some("a".into())), now), vec![]);
        }

        #[test]
        fn a_camera_that_is_lost_stays_so_until_it_is_turned_on_again(
            seen in prop::collection::vec(prop::sample::select(vec![Sight::Frame, Sight::Resting, Sight::Lost]), 0..8),
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            flow.step(recording(0), now);
            flow.step(Input::Camera(Some("a".into())), now);
            prop_assert_eq!(flow.camera(), Some(Watching::Opening));
            let mut wanted = Watching::Opening;
            for sight in seen {
                if wanted != Watching::Lost {
                    wanted = match sight {
                        Sight::Frame => Watching::On,
                        Sight::Resting => Watching::Resting,
                        _ => Watching::Lost,
                    };
                }
                prop_assert_eq!(flow.step(Input::Seen(1, sight), now), vec![]);
                prop_assert_eq!(flow.camera(), Some(wanted));
            }
            flow.step(Input::Camera(Some("a".into())), now);
            prop_assert_eq!(flow.camera(), Some(Watching::Opening));
        }

        #[test]
        fn the_count_waits_for_the_camera_unless_it_is_skipped(
            before in prop::option::of(prop::sample::select(vec![Sight::Frame, Sight::Lost, Sight::Closed(None)])),
            after in prop::sample::select(vec![Sight::Frame, Sight::Resting, Sight::Lost, Sight::Closed(None)]),
            skips in any::<bool>(),
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            let camera = Some("a".to_owned());
            for input in [Input::Toggle, Input::Opened, Input::Chose(Chosen { camera, ..chosen(display(), true) })] {
                flow.step(input, now);
            }
            if let Some(sight) = before.clone() {
                flow.step(Input::Seen(1, sight), now);
            }
            let starts = |effects: &[Effect]| {
                requests(effects).iter().any(|request| matches!(request, Request::Start { .. }))
            };
            let over = flow.step(Input::CountedDown, now);
            prop_assert_eq!((starts(&over), flow.waits_for_the_camera()), (before.is_some(), before.is_none()));
            prop_assert!(starts(&over) != flow.waits_for(Layer::Countdown));
            if before.is_none() {
                prop_assert_eq!(flow.step(Input::Seen(1, Sight::Opening(1)), now), vec![]);
                let last = if skips { Input::Begin } else { Input::Seen(1, after) };
                prop_assert!(starts(&flow.step(last, now)));
            }
            prop_assert!(!flow.waits_for_the_camera());
        }

        #[test]
        fn a_camera_that_is_refused_in_a_recording_stays_lost_unless_it_is_gone(
            during in any::<bool>(), gone in any::<bool>(),
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            let refusal = if gone { Refusal::NoTarget } else { Refusal::Unavailable };
            let why = || Sight::Closed(Some((refusal, "Why not.".to_owned())));
            if during {
                flow.step(recording(0), now);
                flow.step(Input::Camera(Some("a".into())), now);
            } else {
                let camera = Some("a".to_owned());
                for input in [Input::Toggle, Input::Opened, Input::Chose(Chosen { camera, ..chosen(display(), true) })] {
                    flow.step(input, now);
                }
            }
            let told = flow.step(Input::Seen(1, why()), now);
            prop_assert!(told.contains(&Effect::Say("Why not.".to_owned())));
            prop_assert_eq!(flow.camera(), (during && !gone).then_some(Watching::Lost));
            prop_assert!(!flow.watches());
        }

        #[test]
        fn a_change_told_after_a_stop_does_not_bring_the_recording_back(
            discards in any::<bool>(), paused in any::<bool>(), elapsed in 0u64..9000,
        ) {
            let now = Instant::now();
            let mut flow = Flow::default();
            flow.step(recording(0), now);
            flow.step(if discards { Input::Discard } else { Input::Stop }, now);
            flow.step(told(elapsed, paused, Source::On), now);
            prop_assert_eq!(flow.mark(), Some(Mark::Saving));
            prop_assert_eq!(flow.step(Input::Stop, now), vec![]);
            let other = State::Recording {
                id: 2,
                target: display(),
                elapsed_ms: 0,
                paused: false,
                desktop_sound: Source::Off,
                microphone: Source::Off,
                camera: Source::Off,
            };
            flow.step(Input::Heard(other), now);
            prop_assert_eq!(flow.mark(), Some(Mark::Recording(0)));
        }

        #[test]
        fn the_time_goes_on_from_what_the_recorder_said(elapsed in 0u64..20_000_000, later in 0u64..20_000_000) {
            let start = Instant::now();
            let mut flow = Flow::default();
            flow.step(recording(elapsed), start);
            prop_assert_eq!(flow.mark(), Some(Mark::Recording(elapsed / 1000)));
            let now = start + Duration::from_millis(later);
            prop_assert_eq!(flow.tick(now), (elapsed + later) / 1000 != elapsed / 1000);
            let seconds = (elapsed + later) / 1000;
            prop_assert_eq!(flow.mark(), Some(Mark::Recording(seconds)));
            let wait = flow.next_second(now).unwrap();
            prop_assert!(!flow.tick(now + wait.saturating_sub(Duration::from_nanos(1))));
            prop_assert!(flow.tick(now + wait));
            prop_assert_eq!(flow.mark(), Some(Mark::Recording(seconds + 1)));
        }
    }
}
