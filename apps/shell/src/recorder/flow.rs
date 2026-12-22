// SPDX-License-Identifier: MIT
//! The states of one recording, as the person's keys, the lock and the recorder move it.

use std::time::{Duration, Instant};

use crowbar_protocol::recorder::{Refusal, Request, Saved, Source, State, Target};

/// What is said when a request reaches no recorder.
const UNREACHABLE: &str = "Screen recording is unavailable. Try again.";
const SAVING: &str = "The last recording is still being saved.";
const UNREADABLE: &str = "The display could not be read. Try again.";
const DISCARDED: &str = "Recording moved to Trash";
const SAVED_FIRST: &str = "The recording was saved before it could be discarded.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    /// The display is read for the picker.
    Preparing,
    Picking,
    Counting,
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

/// What the person chose in the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chosen {
    pub(crate) target: Target,
    pub(crate) pointer: bool,
    pub(crate) desktop_sound: bool,
    pub(crate) microphone: bool,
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
    /// The picker is open.
    Opened,
    /// The display could not be read for the picker.
    Unreadable,
    /// The person took what to record.
    Chose(Chosen),
    /// The countdown is over, or the person skipped it.
    CountedDown,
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
    Send(Request),
    Say(String),
    /// Say something of a recording that has its file.
    SayOf(Saved, String),
}

/// What the mark says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Starting,
    /// How many whole seconds are recorded.
    Recording(u64),
    Saving,
}

impl Mark {
    pub(crate) fn can_stop(self) -> bool {
        self != Self::Saving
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
    locked: bool,
}

impl Flow {
    pub(crate) fn mark(&self) -> Option<Mark> {
        match self.phase {
            Phase::Idle | Phase::Preparing | Phase::Picking | Phase::Counting => None,
            Phase::Saving => Some(Mark::Saving),
            Phase::Starting { .. } | Phase::Recording { .. } if self.stop != Stop::No => Some(Mark::Saving),
            Phase::Starting { .. } => Some(Mark::Starting),
            Phase::Recording { seconds, .. } => Some(Mark::Recording(seconds)),
        }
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

    pub(crate) fn is_locked(&self) -> bool {
        self.locked
    }

    /// Whether [`Input::Toggle`] ends a recording.
    pub(crate) fn stops(&self) -> bool {
        self.mark().is_some_and(Mark::can_stop)
    }

    pub(crate) fn waits_for(&self, layer: Layer) -> bool {
        self.phase
            == match layer {
                Layer::Preparation => Phase::Preparing,
                Layer::Picker => Phase::Picking,
                Layer::Countdown => Phase::Counting,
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
                if locked { self.abandon() } else { Vec::new() }
            }
            Input::Heard(state) => self.heard(state, now),
            Input::Lost => {
                if self.mark().is_some() {
                    self.phase = Phase::Idle;
                }
                self.stop = Stop::No;
                Vec::new()
            }
            Input::Started => {
                self.asked = false;
                Vec::new()
            }
            Input::Discarded => self.say(DISCARDED),
            Input::SavedFirst(saved) => {
                self.not_ended();
                if self.locked {
                    return Vec::new();
                }
                vec![Effect::SayOf(saved, SAVED_FIRST.to_owned())]
            }
            Input::Refused(asked, why) => self.refused(asked, why),
            _ if self.locked => Vec::new(),
            Input::Toggle if self.phase == Phase::Idle => {
                self.phase = Phase::Preparing;
                self.stop = Stop::No;
                vec![Effect::Pick]
            }
            Input::Toggle if matches!(self.phase, Phase::Picking | Phase::Counting) => self.abandon(),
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
            Input::Opened if self.phase == Phase::Preparing => {
                self.phase = Phase::Picking;
                Vec::new()
            }
            Input::Unreadable if self.phase == Phase::Preparing => {
                self.phase = Phase::Idle;
                self.say(UNREADABLE)
            }
            Input::Chose(chosen) if self.phase == Phase::Picking => {
                self.phase = Phase::Counting;
                self.chosen = Some(chosen);
                vec![Effect::Close, Effect::CountDown]
            }
            Input::CountedDown if self.phase == Phase::Counting => {
                let mut effects = self.abandon();
                if let Some(Chosen {
                    target,
                    pointer,
                    desktop_sound,
                    microphone,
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
            Input::Gone(layer) if self.waits_for(layer) => self.abandon(),
            Input::Opened | Input::Unreadable | Input::Chose(..) | Input::CountedDown | Input::Gone(_) => Vec::new(),
        }
    }

    /// Asks for something of the recording that runs.
    fn change(&self, request: impl FnOnce(Run) -> Option<Request>) -> Vec<Effect> {
        self.run().and_then(request).map(Effect::Send).into_iter().collect()
    }

    fn abandon(&mut self) -> Vec<Effect> {
        if !matches!(self.phase, Phase::Preparing | Phase::Picking | Phase::Counting) {
            return Vec::new();
        }
        self.phase = Phase::Idle;
        vec![Effect::Close]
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
                } else if self.mark().is_some() {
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
        if matches!(self.phase, Phase::Starting { .. }) {
            self.phase = Phase::Idle;
        }
        if self.stop == Stop::Wanted {
            self.stop = Stop::No;
            if why.is_none() {
                self.stop = Stop::Sent(None);
                return vec![Effect::Send(Request::Stop { id: None })];
            }
        }
        if std::mem::take(&mut self.withdrawn) {
            return Vec::new();
        }
        let message = why.map_or_else(|| UNREACHABLE.to_owned(), |(_, message)| message);
        self.say(&message)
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
                Input::Chose(chosen(Target::Window { id: format!("0x{at}") }, pointer))
            }),
            3 => Just(Input::CountedDown),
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
    }

    impl Desktop {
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
                    Effect::CountDown => assert_eq!(self.open.replace(Layer::Countdown), None),
                    Effect::Close => assert!(self.open.take().is_some()),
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
            assert!(self.open.is_none() || flow.mark().is_none());
            assert_eq!(flow.is_locked(), self.locked);
            if self.locked {
                assert_eq!(self.open, None);
                assert!(!effects.iter().any(|effect| matches!(
                    effect,
                    Effect::Pick
                        | Effect::CountDown
                        | Effect::Say(_)
                        | Effect::SayOf(..)
                        | Effect::Send(Request::Start { .. })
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
                        assert_eq!((input, before), (&Input::CountedDown, Some(Layer::Countdown)));
                        let asked = Chosen {
                            target: target.clone(),
                            pointer: *pointer,
                            desktop_sound: *desktop_sound,
                            microphone: *microphone,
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
            match input {
                Input::Heard(State::Idle) if !self.unanswered => assert_eq!(flow.mark(), None),
                Input::Heard(State::Starting { .. } | State::Recording { .. } | State::Saving) => {
                    assert!(flow.mark().is_some());
                }
                Input::Lost => assert_eq!(flow.mark(), None),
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
                if matches!(input, Input::Discard) {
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
                let effects = flow.step(input.clone(), now);
                desktop.follow(&flow, &input, &effects);

                if let Input::SavedFirst(saved) = &input {
                    let said = vec![Effect::SayOf(saved.clone(), SAVED_FIRST.to_owned())];
                    prop_assert_eq!(effects, if desktop.locked { vec![] } else { said });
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
                        None if flow.mark().is_none() => prop_assert_eq!(effects, vec![Effect::Pick]),
                        Some(Layer::Picker | Layer::Countdown) => {
                            prop_assert_eq!(effects, vec![Effect::Close]);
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
