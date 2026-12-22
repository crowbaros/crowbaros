// SPDX-License-Identifier: MIT
//! The states of one recording, as the person's keys, the lock and the recorder move it.

use std::time::{Duration, Instant};

use crowbar_protocol::recorder::{Refusal, Request, State, Target};

/// What is said when a request reaches no recorder.
const UNREACHABLE: &str = "Screen recording is unavailable. Try again.";
const SAVING: &str = "The last recording is still being saved.";
const UNREADABLE: &str = "The display could not be read. Try again.";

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
        /// The recorder has said so, and takes a stop.
        accepted: bool,
    },
    Recording {
        since: Instant,
        seconds: u64,
    },
    Saving,
}

/// Whether the person has asked for the end of the recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stop {
    #[default]
    No,
    /// Before the recorder said it had one to end.
    Wanted,
    Sent,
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
    /// The picker is open.
    Opened,
    /// The display could not be read for the picker.
    Unreadable,
    /// The person took what to record, and whether with the pointer.
    Chose(Target, bool),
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
    /// A request was refused, or reached no recorder.
    Refused(Asked, Option<(Refusal, String)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    Start,
    Stop,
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
    chosen: Option<(Target, bool)>,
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
        let Phase::Recording { since, .. } = self.phase else {
            return None;
        };
        let past = now.saturating_duration_since(since).subsec_nanos();
        Some(Duration::from_nanos(u64::from(1_000_000_000 - past)))
    }

    /// Counts the whole seconds recorded by `now`. True if the mark says another time.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        let Phase::Recording { since, seconds } = &mut self.phase else {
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
            Input::Opened if self.phase == Phase::Preparing => {
                self.phase = Phase::Picking;
                Vec::new()
            }
            Input::Unreadable if self.phase == Phase::Preparing => {
                self.phase = Phase::Idle;
                self.say(UNREADABLE)
            }
            Input::Chose(target, pointer) if self.phase == Phase::Picking => {
                self.phase = Phase::Counting;
                self.chosen = Some((target, pointer));
                vec![Effect::Close, Effect::CountDown]
            }
            Input::CountedDown if self.phase == Phase::Counting => {
                let mut effects = self.abandon();
                if let Some((target, pointer)) = self.chosen.take() {
                    self.phase = Phase::Starting { accepted: false };
                    self.asked = true;
                    self.withdrawn = false;
                    effects.push(Effect::Send(Request::Start { target, pointer }));
                }
                effects
            }
            Input::Gone(layer) if self.waits_for(layer) => self.abandon(),
            Input::Opened | Input::Unreadable | Input::Chose(..) | Input::CountedDown | Input::Gone(_) => Vec::new(),
        }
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
        let takes_one = matches!(self.phase, Phase::Starting { accepted: true } | Phase::Recording { .. });
        if self.stop != Stop::Wanted || !takes_one {
            return Vec::new();
        }
        self.stop = Stop::Sent;
        vec![Effect::Send(Request::Stop)]
    }

    fn heard(&mut self, state: State, now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        if state != State::Idle {
            effects = self.abandon();
        }
        let waits = self.asked && self.stop == Stop::Wanted;
        if !waits && (self.stop == Stop::Sent || matches!(state, State::Idle | State::Saving)) {
            self.stop = Stop::No;
        }
        match state {
            State::Idle => {
                if let (Phase::Starting { accepted }, true) = (&mut self.phase, self.asked) {
                    *accepted = false;
                } else if self.mark().is_some() {
                    self.phase = Phase::Idle;
                }
            }
            State::Starting { .. } => self.phase = Phase::Starting { accepted: true },
            State::Recording { elapsed_ms, .. } => {
                let elapsed = Duration::from_millis(elapsed_ms);
                self.phase = Phase::Recording {
                    since: now.checked_sub(elapsed).unwrap_or(now),
                    seconds: elapsed.as_secs(),
                };
            }
            State::Saving => self.phase = Phase::Saving,
        }
        effects.extend(self.send_stop());
        effects
    }

    fn refused(&mut self, asked: Asked, why: Option<(Refusal, String)>) -> Vec<Effect> {
        if asked == Asked::Stop {
            if self.stop == Stop::Sent {
                self.stop = Stop::No;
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
                self.stop = Stop::Sent;
                return vec![Effect::Send(Request::Stop)];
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

    fn recording(elapsed_ms: u64) -> Input {
        Input::Heard(State::Recording {
            target: display(),
            elapsed_ms,
        })
    }

    fn inputs() -> impl Strategy<Value = Input> {
        let refused = (
            prop::sample::select(vec![Asked::Start, Asked::Stop]),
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
                Input::Chose(Target::Window { id: format!("0x{at}") }, pointer)
            }),
            3 => Just(Input::CountedDown),
            1 => prop::sample::select(vec![Layer::Preparation, Layer::Picker, Layer::Countdown]).prop_map(Input::Gone),
            1 => any::<bool>().prop_map(Input::Lock),
            1 => Just(Input::Heard(State::Idle)),
            1 => Just(Input::Heard(State::Starting { target: display() })),
            1 => (0u64..9000).prop_map(recording),
            1 => Just(Input::Heard(State::Saving)),
            1 => Just(Input::Lost),
            1 => Just(Input::Started),
            1 => refused.prop_map(|(asked, why)| Input::Refused(asked, why)),
        ]
    }

    /// Orders in which most of what is told comes to a start the shell asked for.
    fn told_of_starts() -> impl Strategy<Value = Vec<Input>> {
        let start = vec![
            Input::Lock(false),
            Input::Heard(State::Idle),
            Input::Toggle,
            Input::Opened,
            Input::Chose(display(), true),
            Input::CountedDown,
        ];
        let refused = Some((Refusal::Unavailable, "Why not.".to_owned()));
        let answers = prop::sample::select(vec![
            Input::Stop,
            Input::Started,
            Input::Lost,
            Input::Heard(State::Idle),
            Input::Heard(State::Starting { target: display() }),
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
        chosen: Option<(Target, bool)>,
        unanswered: bool,
        stops: usize,
        /// The recorder was last heard recording, and no stop was sent since.
        recording: bool,
    }

    impl Desktop {
        /// An answer comes only to what was asked.
        fn can_be_told(&self, input: &Input) -> bool {
            match input {
                Input::Started | Input::Refused(Asked::Start, _) => self.unanswered,
                Input::Refused(Asked::Stop, _) => self.stops > 0,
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
                    Effect::Send(_) | Effect::Say(_) => {}
                }
            }
            match input {
                Input::Lock(locked) => self.locked = *locked,
                Input::Opened if self.open == Some(Layer::Preparation) => self.open = Some(Layer::Picker),
                Input::Unreadable if self.open == Some(Layer::Preparation) => self.open = None,
                Input::Chose(target, pointer) if before == Some(Layer::Picker) => {
                    self.chosen = Some((target.clone(), *pointer));
                }
                Input::Started | Input::Refused(Asked::Start, _) => self.unanswered = false,
                Input::Refused(Asked::Stop, _) => self.stops -= 1,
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
                    Effect::Pick | Effect::CountDown | Effect::Say(_) | Effect::Send(Request::Start { .. })
                )));
            }
            match input {
                Input::Heard(state) => self.recording = matches!(state, State::Recording { .. }),
                Input::Lost => self.recording = false,
                _ => {}
            }
            for request in requests(effects) {
                match request {
                    Request::Start { target, pointer } => {
                        assert_eq!((input, before), (&Input::CountedDown, Some(Layer::Countdown)));
                        assert_eq!(self.chosen, Some((target.clone(), *pointer)));
                        self.unanswered = true;
                    }
                    Request::Stop => {
                        assert!(!flow.stops());
                        self.recording = false;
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
                let ends = matches!(input, Input::Toggle | Input::Stop) && flow.stops() && !flow.is_locked();
                let effects = flow.step(input.clone(), now);
                desktop.follow(&flow, &input, &effects);
                let owed = press.owes(&input, ends, &effects);
                let sent = requests(&effects).into_iter().filter(|request| **request == Request::Stop).count();
                prop_assert_eq!(sent, owed, "{:?}", input);
                if let Input::Refused(asked, why) = &input {
                    let quiet = match asked {
                        Asked::Start => press.withdrawn,
                        Asked::Stop => matches!(why, Some((Refusal::NotRecording, _))),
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
