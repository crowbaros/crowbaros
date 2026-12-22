// SPDX-License-Identifier: MIT
use std::{collections::VecDeque, io::Write, os::unix::net::UnixStream, time::Instant};

use crowbar_protocol::recorder::{Reply, Seen, Source, State};
use proptest::prelude::*;

use super::*;
use crate::channel::{Receiver, Sender, channel};

/// What happens next, to the connection of a camera that a number picks.
#[derive(Clone, Copy, Debug)]
enum Act {
    TurnsOn,
    TurnsOff,
    /// The recording ends, and another begins.
    Ends,
    Locks(bool),
    /// The recorder goes on with a camera: it says that it opens, opens it, sends a frame, closes
    /// it, and says so.
    GoesOn(usize),
    /// The recorder hangs up, once it closed the camera.
    HangsUp(usize),
    /// The shell takes in the oldest thing it was told.
    Hears,
}

fn acts() -> impl Strategy<Value = Act> {
    prop_oneof![
        3 => Just(Act::TurnsOn),
        2 => Just(Act::TurnsOff),
        1 => Just(Act::Ends),
        1 => any::<bool>().prop_map(Act::Locks),
        10 => (0usize..4).prop_map(Act::GoesOn),
        2 => (0usize..4).prop_map(Act::HangsUp),
        12 => Just(Act::Hears),
    ]
}

/// Where the recorder is with a camera.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Closed,
    /// It said that the camera opens.
    Said,
    Open,
    /// It closed the camera and did not say so.
    Shut,
}

struct Connection {
    turn: u64,
    stream: UnixStream,
    at: At,
    frames: u32,
    /// How many openings were said and not heard.
    unheard: usize,
}

/// The shell's flow and mirrors, with a recorder that keeps to what [`Seen`] promises.
struct Desk {
    flow: Flow,
    mirror: Option<Mirror>,
    connections: Vec<Connection>,
    told: Sender<(u64, Sight)>,
    hears: Receiver<(u64, Sight)>,
    waits: VecDeque<(u64, Sight)>,
}

fn state(id: u64) -> State {
    State::Recording {
        id,
        target: Target::Display { output: "DP-1".into() },
        elapsed_ms: 0,
        paused: false,
        desktop_sound: Source::Off,
        microphone: Source::Off,
        camera: Source::Off,
        thread: None,
    }
}

fn say(mut stream: &UnixStream, message: &impl serde::Serialize) {
    writeln!(stream, "{}", serde_json::to_string(message).unwrap()).unwrap();
}

impl Desk {
    fn new() -> Self {
        let (told, hears) = channel();
        let mut desk = Self {
            flow: Flow::default(),
            mirror: None,
            connections: Vec::new(),
            told,
            hears,
            waits: VecDeque::new(),
        };
        desk.tell(Input::Heard(state(1)));
        desk
    }

    fn tell(&mut self, input: Input) {
        for effect in self.flow.step(input, Instant::now()) {
            match effect {
                Effect::Watch(turn, ..) => {
                    let (ours, theirs) = UnixStream::pair().unwrap();
                    let told = self.told.clone();
                    let tell = move |sight| told.send((turn, sight)).is_ok();
                    self.mirror = Some(Mirror::open(turn, move || Ok(ours), tell));
                    say(&theirs, &Reply::Changed);
                    self.connections.push(Connection {
                        turn,
                        stream: theirs,
                        at: At::Closed,
                        frames: 0,
                        unheard: 0,
                    });
                }
                Effect::Unwatch(_) => self.mirror = None,
                other => assert!(matches!(other, Effect::Say(_)), "{other:?}"),
            }
        }
    }

    /// Waits until the mirror's own thread passed on what the recorder said.
    fn passes_on(&mut self) {
        self.waits.push_back(self.hears.recv_blocking().unwrap());
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::TurnsOn => self.tell(Input::Camera(Some("a".into()))),
            Act::TurnsOff => self.tell(Input::Camera(None)),
            Act::Ends => {
                self.tell(Input::Heard(State::Idle));
                self.tell(Input::Heard(state(2)));
            }
            Act::Locks(locked) => self.tell(Input::Lock(locked)),
            Act::GoesOn(which) => {
                let count = self.connections.len();
                let Some(on) = self.connections.get_mut(which % count.max(1)) else {
                    return;
                };
                match on.at {
                    At::Closed => {
                        say(&on.stream, &Seen::Opening { opening: 1 });
                        (on.at, on.frames) = (At::Said, 0);
                        on.unheard += 1;
                        self.passes_on();
                    }
                    At::Said => on.at = At::Open,
                    At::Open if on.frames < 2 => {
                        let taken = self.mirror.as_ref().is_some_and(|mirror| mirror.turn == on.turn);
                        on.frames += 1;
                        if taken {
                            say(&on.stream, &Seen::Frame { side: 1 });
                            (&on.stream).write_all(&[0; 4]).unwrap();
                            self.passes_on();
                            self.mirror.as_ref().and_then(Mirror::take_frame).unwrap();
                        }
                    }
                    At::Open => on.at = At::Shut,
                    At::Shut => {
                        say(&on.stream, if on.turn % 2 == 0 { &Seen::Resting } else { &Seen::Lost });
                        on.at = At::Closed;
                        self.passes_on();
                    }
                }
            }
            Act::HangsUp(which) => {
                let count = self.connections.len();
                let which = which % count.max(1);
                if self.connections.get(which).is_some_and(|on| on.at != At::Open) {
                    drop(self.connections.remove(which));
                    self.passes_on();
                }
            }
            Act::Hears => {
                let Some((turn, sight)) = self.waits.pop_front() else {
                    return;
                };
                let of = self.connections.iter_mut().find(|on| on.turn == turn);
                if let Some(on) = of.filter(|_| matches!(sight, Sight::Opening(_))) {
                    on.unheard -= 1;
                }
                self.tell(Input::Seen(turn, sight));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// The one rule: the sign is up from before a camera is opened until after it is closed. The
    /// shell keeps it as soon as it hears what the recorder says before each opening.
    #[test]
    fn in_every_order_the_sign_is_up_for_all_the_time_a_camera_is_open(told in prop::collection::vec(acts(), 1..80)) {
        let mut desk = Desk::new();
        for act in told {
            desk.act(act);
            for on in &desk.connections {
                let open = on.at == At::Open && on.unheard == 0;
                prop_assert!(!open || desk.flow.watches(), "{act:?}: {:?} is open with no sign", on.turn);
            }
            prop_assert!(!desk.flow.watches() || desk.flow.mark().is_some());
        }
        desk.tell(Input::Camera(None));
        while let Some(on) = desk.connections.pop() {
            drop(on);
            desk.passes_on();
        }
        while !desk.waits.is_empty() {
            desk.act(Act::Hears);
        }
        prop_assert!(!desk.flow.watches(), "the sign is up and no camera is open");
    }
}
