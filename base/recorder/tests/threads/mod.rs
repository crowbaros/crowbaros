// SPDX-License-Identifier: MIT
//! Recordings Fulcrum allows a thread: what the recorder takes from the
//! ticket, where the file goes, what it says of it, and what the person can do.

use super::fulcrum::{Allowed, Do};
use super::program::{Recorder, SCENE, STUB, WAIT, display, probe, refusal, saved};
use crowbar_ipc::line::{line_exchange_with_timeouts, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{
    Ending, Event, Heard, MAX_LINE, Made, Microphone, Refusal, Reply, Request, Source, State, Target,
};
use fulcrum_wire::protocol::crowbar_recorder_v1::crowbar_recorder_grant_v1::ending;
use nix::sys::signal::Signal;
use std::io::BufReader;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) const THREAD: &str = "t-0123456789ab";
pub(super) const TICKET: &str = "0123456789abcdef0123456789abcdef";
const OTHER_TICKET: &str = "fedcba9876543210fedcba9876543210";
const FIRST: [&str; 3] = ["58", "first", "First Microphone"];

pub(super) fn allowed() -> Allowed {
    Allowed {
        thread: THREAD.into(),
        window: false,
        desktop_sound: false,
        seconds: 60,
        microphone: None,
    }
}

/// The answers to one start for a thread, and the file it is to be.
pub(super) struct Begun(BufReader<UnixStream>, String);

impl Begun {
    pub(super) fn next(&mut self) -> Reply {
        serde_json::from_slice(&read_buffered_bounded_bytes(&mut self.0, MAX_LINE, false).unwrap()).unwrap()
    }

    pub(super) fn made(&mut self) -> Made {
        match self.next() {
            Reply::Made(made) => made,
            other => panic!("{other:?}"),
        }
    }
}

impl Recorder {
    fn thread_folder(&self, thread: &str) -> PathBuf {
        self.folder.path().join("threads").join(thread).join("recordings")
    }

    pub(super) fn has_thread(&self, thread: &str) {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(self.thread_folder(thread))
            .unwrap();
    }

    pub(super) fn start_for_thread(&self, ticket: &str) -> Begun {
        let stream = UnixStream::connect(self.folder.path().join("person/socket")).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let ticket = ticket.to_owned();
        write_json_line(&mut &stream, &Request::StartForThread { ticket }).unwrap();
        Begun(BufReader::new(stream), String::new())
    }

    /// Begins a recording that Fulcrum allows as `what`.
    pub(super) fn begins_for_thread(&self, what: Allowed) -> Begun {
        self.has_thread(&what.thread);
        self.fulcrum.allows(TICKET, what);
        let mut begun = self.start_for_thread(TICKET);
        let Reply::Began { path } = begun.next() else {
            panic!("it did not begin");
        };
        begun.1 = path;
        begun
    }

    pub(super) fn stop_for_thread(&self, ticket: &str) -> Reply {
        self.ask(&Request::StopForThread { ticket: ticket.into() })
    }

    pub(super) fn thread_files(&self, thread: &str) -> Vec<String> {
        std::fs::read_dir(self.thread_folder(thread))
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

#[test]
fn a_recording_for_a_thread_is_in_its_files_and_nothing_tells_the_person_it_is_saved() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut follower = recorder.follow();
    let mut begun = recorder.begins_for_thread(Allowed {
        window: true,
        ..allowed()
    });
    let State::Recording { thread, target, .. } = recorder.status() else {
        panic!("not recording");
    };
    assert_eq!(thread.as_deref(), Some(THREAD));
    assert_eq!(target, Target::Window { id: "0x2a".into() });
    assert!(
        !recorder.fulcrum.seen().listed,
        "it lists the person's windows for a thread"
    );
    assert!(
        !recorder.fulcrum.seen().pointer,
        "the person's pointer is in it, and in no capture of the Agent's"
    );
    std::thread::sleep(Duration::from_millis(500));
    let Reply::Made(made) = recorder.stop_for_thread(TICKET) else {
        panic!("it is not stopped");
    };
    assert_eq!(begun.made(), made, "both who began it and who stopped it hear the same");
    assert_eq!(begun.1, made.path, "it is another file than it was to be");
    assert_eq!(made.ending, Ending::Stopped);
    assert!((400..3000).contains(&made.length_ms), "{made:?}");
    assert_eq!((made.desktop_sound, made.microphone), (None, None));
    let path = PathBuf::from(&made.path);
    assert_eq!(path.parent(), Some(recorder.thread_folder(THREAD).as_path()));
    let file = std::fs::metadata(&path).unwrap();
    assert_eq!((file.len(), file.permissions().mode() & 0o777), (made.bytes, 0o600));
    assert_eq!(recorder.thread_files(THREAD).len(), 1, "something is left beside it");
    assert!(recorder.files().is_empty(), "it is in the person's folder");

    let mut threads = Vec::new();
    loop {
        match follower.next() {
            Event::State { status: State::Idle } if threads.is_empty() => {}
            Event::State { status: State::Idle } => break,
            Event::State { status } => threads.push(status.thread().map(str::to_owned)),
            other => panic!("the shell is told {other:?}"),
        }
    }
    let named = Some(THREAD.to_owned());
    assert_eq!(threads, [named.clone(), named, None], "starting, recording, and saving");
}

#[test]
fn a_ticket_is_all_that_counts_and_one_that_is_not_good_starts_nothing() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    recorder.has_thread(THREAD);
    assert_eq!(refusal(recorder.start_for_thread(TICKET).next()), Refusal::NotAllowed);
    assert_eq!(recorder.status(), State::Idle);

    let mut begun = recorder.begins_for_thread(allowed());
    for wrong in ["", "key of 0123456789abcdef0123456789abcdef", &TICKET[1..]] {
        assert_eq!(
            refusal(recorder.stop_for_thread(wrong)),
            Refusal::NotRecording,
            "{wrong:?}"
        );
    }
    assert!(matches!(recorder.status(), State::Recording { .. }));
    assert!(matches!(recorder.stop_for_thread(TICKET), Reply::Made(_)));
    begun.made();
    assert_eq!(
        refusal(recorder.start_for_thread(TICKET).next()),
        Refusal::NotAllowed,
        "used twice"
    );
    assert_eq!(refusal(recorder.stop_for_thread(TICKET)), Refusal::NotRecording);

    assert_eq!(recorder.begin(display()), Reply::Started);
    assert_eq!(
        refusal(recorder.stop_for_thread(TICKET)),
        Refusal::NotRecording,
        "a ticket stops the person's recording"
    );
    saved(recorder.ask(&Request::Stop { id: None }));
    assert_eq!(recorder.files().len(), 1);
}

#[test]
fn a_thread_with_no_private_folder_of_its_own_records_nothing() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let outside = recorder.folder.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    for (thread, make) in [
        ("t-gone", None),
        ("t-open", Some(0o755)),
        ("..", None),
        ("t-0/../../outside", None),
    ] {
        if let Some(mode) = make {
            recorder.has_thread(thread);
            std::fs::set_permissions(recorder.thread_folder(thread), PermissionsExt::from_mode(mode)).unwrap();
        }
        let thread = thread.to_owned();
        recorder.fulcrum.allows(TICKET, Allowed { thread, ..allowed() });
        assert_eq!(refusal(recorder.start_for_thread(TICKET).next()), Refusal::Unavailable);
    }
    std::os::unix::fs::symlink(&outside, recorder.folder.path().join("threads/t-open/link")).unwrap();
    recorder.has_thread("t-link");
    std::fs::remove_dir(recorder.thread_folder("t-link")).unwrap();
    std::os::unix::fs::symlink(&outside, recorder.thread_folder("t-link")).unwrap();
    let thread = "t-link".to_owned();
    recorder.fulcrum.allows(TICKET, Allowed { thread, ..allowed() });
    assert_eq!(refusal(recorder.start_for_thread(TICKET).next()), Refusal::Unavailable);
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(recorder.status(), State::Idle);
}

#[test]
fn it_ends_at_its_limit_whoever_forgets_it() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let began = Instant::now();
    let mut begun = recorder.begins_for_thread(Allowed {
        seconds: 1,
        ..allowed()
    });
    let made = begun.made();
    assert_eq!(made.ending, Ending::TimeLimit);
    assert!((900..=1100).contains(&made.length_ms), "{made:?}");
    assert!(began.elapsed() < Duration::from_secs(10));
    assert_eq!(recorder.status(), State::Idle);
}

#[test]
fn what_ends_it_is_told_and_what_there_is_of_it_is_saved() {
    for (order, told) in [
        (Do::EndGrant(ending::SHARE_ENDED), Ending::ShareEnded),
        (Do::EndGrant(ending::TURN_ENDED), Ending::TurnEnded),
        (Do::EndGrant(ending::STOPPED), Ending::Stopped),
        (Do::Lock, Ending::Locked),
    ] {
        let recorder = Recorder::start(SCENE, Some(STUB));
        let mut begun = recorder.begins_for_thread(allowed());
        std::thread::sleep(Duration::from_millis(300));
        recorder.fulcrum.tell(order);
        let made = begun.made();
        assert_eq!(made.ending, told);
        assert!(made.length_ms >= 200, "{made:?}");
        assert_eq!(recorder.thread_files(THREAD).len(), 1);
    }
}

#[test]
fn the_person_can_stop_and_discard_it_and_do_nothing_else_to_it() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    recorder.hears(&["microphone"]);
    let mut begun = recorder.begins_for_thread(Allowed {
        microphone: Some(FIRST),
        ..allowed()
    });
    for request in [
        Request::Pause { id: None },
        Request::Resume { id: None },
        Request::Microphone { id: None, on: true },
    ] {
        assert_eq!(refusal(recorder.ask(&request)), Refusal::ForThread, "{request:?}");
    }
    recorder.until(|state| {
        matches!(
            state,
            State::Recording {
                microphone: Source::On,
                ..
            }
        )
    });
    assert_eq!(
        recorder.ask(&Request::Microphone { id: None, on: false }),
        Reply::Changed
    );
    assert!(!recorder.listens_to("microphone"));
    assert_eq!(
        refusal(recorder.ask(&Request::Microphone { id: None, on: true })),
        Refusal::ForThread,
        "it can be turned on again"
    );
    assert_eq!(
        saved(recorder.ask(&Request::Stop { id: None })).ending,
        Ending::PersonStopped
    );
    let made = begun.made();
    assert_eq!(made.ending, Ending::PersonStopped);
    assert!(!made.microphone.unwrap().lost, "turned off is not lost: {made:?}");

    let mut begun = recorder.begins_for_thread(allowed());
    assert_eq!(recorder.ask(&Request::Discard { id: None }), Reply::Discarded);
    assert_eq!(begun.next(), Reply::Discarded);
    assert_eq!(recorder.thread_files(THREAD).len(), 1, "the discarded one stays");
    assert_eq!(
        recorder.begin(display()),
        Reply::Started,
        "the person cannot record after it"
    );
}

#[test]
fn a_discard_that_cannot_reach_the_trash_is_still_the_persons_end_of_it() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut begun = recorder.begins_for_thread(allowed());
    let data = recorder.folder.path().join(".local/share");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("Trash"), "in the way").unwrap();
    let Reply::Refused { message, .. } = recorder.ask(&Request::Discard { id: None }) else {
        panic!("it is said to be in the Trash");
    };
    assert!(message.contains("It is kept"), "{message}");
    let ending = Ending::PersonStopped;
    assert_eq!(begun.next(), Reply::Unsaved { ending, message });
    assert!(std::path::Path::new(&begun.1).is_file(), "its file is not kept");
}

#[test]
fn a_thread_learns_no_more_of_the_persons_recording_than_that_one_runs() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    recorder.hears(&["microphone"]);
    recorder.has_thread(THREAD);
    recorder.fulcrum.allows(TICKET, allowed());
    assert_eq!(recorder.begin(display()), Reply::Started);
    let plain = Reply::Refused {
        refusal: Refusal::AlreadyRecording,
        message: "A recording is already running.".into(),
    };
    for microphone in [false, true] {
        assert_eq!(recorder.ask(&Request::Prepare { microphone }), plain);
    }
    assert_eq!(recorder.start_for_thread(TICKET).next(), plain);
    saved(recorder.ask(&Request::Stop { id: None }));
    let mut begun = recorder.start_for_thread(TICKET);
    assert!(
        matches!(begun.next(), Reply::Began { .. }),
        "a refusal for the person's recording used up the ticket"
    );
}

#[test]
fn the_microphone_asked_for_is_the_default_by_its_serial_and_no_other_is_heard() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    recorder.hears(&["microphone"]);
    let named = |[serial, name, description]: [&str; 3]| Microphone {
        serial: serial.into(),
        name: name.into(),
        description: description.into(),
    };
    let ready = |recorder: &Recorder| recorder.ask(&Request::Prepare { microphone: true });
    assert_eq!(
        recorder.ask(&Request::Prepare { microphone: false }),
        Reply::Ready { microphone: None }
    );
    let microphone = Some(named(FIRST));
    assert_eq!(ready(&recorder), Reply::Ready { microphone });

    let mut begun = recorder.begins_for_thread(Allowed {
        microphone: Some(FIRST),
        ..allowed()
    });
    recorder.defaults_to("second");
    recorder.until(|state| {
        matches!(
            state,
            State::Recording {
                microphone: Source::On,
                ..
            }
        )
    });
    let until = Instant::now() + WAIT;
    while !recorder.listens_to("microphone") {
        assert!(Instant::now() < until, "nothing listens");
        std::thread::sleep(Duration::from_millis(10));
    }
    let heard = std::fs::read_to_string(recorder.folder.path().join("tools/heard-microphone")).unwrap();
    assert!(heard.starts_with("--target 58 "), "{heard}");
    recorder.stop_for_thread(TICKET);
    begun.made();

    let list = recorder.folder.path().join("tools/microphones");
    recorder.defaults_to("first");
    for (there, why) in [
        ("59 first First Microphone\n", "another has taken its place"),
        ("58 first Another Microphone\n", "its serial is another's now"),
        (
            "58 first First Microphone\n60 first First Microphone\n",
            "two look alike",
        ),
        ("", "it is gone"),
    ] {
        std::fs::write(&list, there).unwrap();
        recorder.fulcrum.allows(
            TICKET,
            Allowed {
                microphone: Some(FIRST),
                ..allowed()
            },
        );
        assert_eq!(
            refusal(recorder.start_for_thread(TICKET).next()),
            Refusal::NoMicrophone,
            "{why}"
        );
        assert!(!recorder.listens_to("microphone"), "{why}");
    }
    std::fs::write(&list, "58 first One\n60 first Two\n").unwrap();
    assert_eq!(refusal(ready(&recorder)), Refusal::NoMicrophone, "two are the default");
    std::fs::write(&list, "").unwrap();
    assert_eq!(refusal(ready(&recorder)), Refusal::NoMicrophone, "none is there");
}

#[test]
fn what_was_heard_is_told_and_never_a_microphone_that_was_lost() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop", "microphone"]);
    let mut begun = recorder.begins_for_thread(Allowed {
        desktop_sound: true,
        microphone: Some(FIRST),
        ..allowed()
    });
    recorder.until(|state| {
        matches!(
            state,
            State::Recording {
                microphone: Source::On,
                desktop_sound: Source::On,
                ..
            }
        )
    });
    std::thread::sleep(Duration::from_secs(2));
    recorder.loses("microphone");
    recorder.until(|state| {
        matches!(
            state,
            State::Recording {
                microphone: Source::Lost,
                ..
            }
        )
    });
    std::thread::sleep(Duration::from_secs(2));
    recorder.stop_for_thread(TICKET);
    let made = begun.made();
    let (desktop, microphone) = (made.desktop_sound.unwrap(), made.microphone.unwrap());
    assert!(!desktop.lost && !desktop.silent, "{made:?}");
    assert!(desktop.heard_ms + 1500 > made.length_ms, "{made:?}");
    assert!(microphone.lost && !microphone.silent, "{made:?}");
    assert!(
        (500..made.length_ms - 1500).contains(&microphone.heard_ms),
        "a lost microphone is said to be heard: {made:?}"
    );
    let length: f64 = probe(&made.path)["duration"].parse().unwrap();
    assert!(
        (length * 1000.0 - made.length_ms as f64).abs() < 100.0,
        "{length} s: {made:?}"
    );

    let mut begun = recorder.begins_for_thread(Allowed {
        microphone: Some(FIRST),
        ..allowed()
    });
    recorder.until(|state| {
        matches!(
            state,
            State::Recording {
                microphone: Source::Lost,
                ..
            }
        )
    });
    recorder.stop_for_thread(TICKET);
    assert_eq!(
        begun.made().microphone,
        Some(Heard {
            heard_ms: 0,
            silent: true,
            lost: true
        }),
        "a microphone that gave nothing"
    );
}

#[test]
fn what_a_killed_recorder_left_goes_to_its_thread_and_a_deleted_threads_goes_nowhere() {
    let mut recorder = Recorder::start(SCENE, Some(STUB));
    let mut begun = recorder.begins_for_thread(allowed());
    std::thread::sleep(Duration::from_millis(500));
    recorder.signal(Signal::SIGKILL);
    assert!(read_buffered_bounded_bytes(&mut begun.0, MAX_LINE, false).is_err());
    recorder.child = Recorder::spawn(recorder.folder.path(), &recorder.fulcrum);
    let mut follower = recorder.follow();
    let until = Instant::now() + WAIT;
    while !recorder
        .thread_files(THREAD)
        .iter()
        .any(|name| begun.1.ends_with(name.as_str()))
    {
        assert!(Instant::now() < until, "{:?}", recorder.thread_files(THREAD));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(recorder.files().is_empty());

    let mut begun = recorder.begins_for_thread(Allowed {
        thread: "t-deleted".into(),
        ..allowed()
    });
    loop {
        match follower.next() {
            Event::State {
                status: State::Starting { .. },
            } => break,
            Event::State { .. } => {}
            other => panic!("the shell is told {other:?}"),
        }
    }
    std::fs::remove_dir_all(recorder.folder.path().join("threads/t-deleted")).unwrap();
    recorder.stop_for_thread(TICKET);
    assert!(matches!(
        begun.next(),
        Reply::Unsaved {
            ending: Ending::Stopped,
            ..
        }
    ));
    assert!(
        !recorder.folder.path().join("threads/t-deleted").exists(),
        "a deleted thread's folder is back"
    );
    assert_eq!(recorder.status(), State::Idle);
}

#[test]
fn an_ask_of_the_shells_socket_is_held_to_the_same_rules() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let _begun = recorder.begins_for_thread(allowed());
    let shell = recorder.folder.path().join("surface");
    let reply: Reply = line_exchange_with_timeouts(&shell, &Request::Pause { id: None }, MAX_LINE, WAIT, WAIT).unwrap();
    assert_eq!(refusal(reply), Refusal::ForThread);
    let reply: Reply = line_exchange_with_timeouts(&shell, &Request::Stop { id: None }, MAX_LINE, WAIT, WAIT).unwrap();
    assert_eq!(saved(reply).ending, Ending::PersonStopped);
}

#[test]
fn the_persons_start_ends_a_threads_recording_saves_it_and_begins() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut begun = recorder.begins_for_thread(allowed());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(recorder.begin(display()), Reply::Started);
    let made = begun.made();
    assert_eq!((made.ending, &made.path), (Ending::PersonStopped, &begun.1));
    assert!(made.bytes > 0 && std::fs::metadata(&made.path).unwrap().len() == made.bytes);
    assert_eq!(recorder.status().thread(), None, "what runs is not the person's");
    assert!(recorder.thread_files(THREAD).len() == 1);
    recorder.fulcrum.allows(OTHER_TICKET, allowed());
    assert_eq!(
        refusal(recorder.start_for_thread(OTHER_TICKET).next()),
        Refusal::AlreadyRecording,
        "a thread's start ends the person's"
    );
    assert_eq!(saved(recorder.ask(&Request::Stop { id: None })).ending, Ending::Stopped);
}

#[test]
fn who_follows_hears_idle_between_a_threads_recording_and_the_persons_that_overtakes_it() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut follower = recorder.follow();
    let _begun = recorder.begins_for_thread(allowed());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(recorder.begin(display()), Reply::Started);
    let mut threads = Vec::new();
    let mut was_idle = false;
    let own = loop {
        let Event::State { status } = follower.next() else {
            continue;
        };
        match &status {
            State::Idle => was_idle = true,
            State::Starting { id, .. } | State::Recording { id, .. } if status.thread().is_some() => {
                assert!(!was_idle);
                threads.push(*id);
            }
            State::Starting { id, .. } | State::Recording { id, .. } => break *id,
            State::Saving => {}
        }
    };
    assert!(
        was_idle && !threads.is_empty() && !threads.contains(&own),
        "{threads:?} and {own}"
    );
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_start_beside_a_tickets_redemption_loses_neither_the_ticket_nor_the_persons_recording() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    recorder.has_thread(THREAD);
    for wait in [0, 5, 20, 40, 80, 120] {
        recorder.fulcrum.allows(TICKET, allowed());
        let mut begun = recorder.start_for_thread(TICKET);
        std::thread::sleep(Duration::from_millis(wait));
        assert_eq!(recorder.begin(display()), Reply::Started, "after {wait} ms");
        assert_eq!(recorder.status().thread(), None);
        let first = begun.next();
        let spent = match &first {
            Reply::Began { .. } => {
                assert_eq!(begun.made().ending, Ending::PersonStopped);
                true
            }
            Reply::Refused { refusal, .. } if *refusal == Refusal::PersonStopped => true,
            Reply::Refused { refusal, .. } if *refusal == Refusal::AlreadyRecording => false,
            other => panic!("after {wait} ms: {other:?}"),
        };
        saved(recorder.ask(&Request::Stop { id: None }));
        if !spent {
            let mut begun = recorder.start_for_thread(TICKET);
            let next = begun.next();
            assert!(
                matches!(next, Reply::Began { .. }),
                "after {wait} ms, the ticket: {next:?}"
            );
            recorder.stop_for_thread(TICKET);
        }
    }
}

#[test]
fn two_recordings_of_one_second_are_two_files_known_from_the_start() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut paths = Vec::new();
    for _ in 0..3 {
        let mut begun = recorder.begins_for_thread(allowed());
        recorder.stop_for_thread(TICKET);
        assert_eq!(begun.made().path, begun.1);
        paths.push(begun.1);
    }
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 3, "{paths:?}");
}
