// SPDX-License-Identifier: MIT
//! The recorder as a program, with a stand-in for Fulcrum and with FFmpeg or
//! a stand-in for it.

#[cfg(test)]
mod camera;
#[cfg(test)]
mod fulcrum;
#[cfg(test)]
mod program;
#[cfg(test)]
mod sound;
#[cfg(test)]
mod tools;

use crowbar_ipc::line::line_exchange_with_timeouts;
use crowbar_protocol::recorder::{Ending, Event, MAX_LINE, Refusal, Reply, Request, State, Target};
use fulcrum::{DISPLAY, Do, Scene, Seen};
use nix::sys::signal::Signal;
use program::{
    ENDLESS, FRAGMENT, HEAD, Recorder, SCENE, STUB, STUCK, WAIT, display, index_is_first, probe, refusal, saved,
    starts_and_tries, window,
};
use std::path::Path;
use std::time::{Duration, Instant};
use tools::installed;

#[test]
fn a_recording_is_one_at_a_time_and_followed_from_start_to_file() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut follower = recorder.follow();
    assert_eq!(follower.next(), Event::State { status: State::Idle });
    assert_eq!(
        refusal(recorder.ask(&Request::Stop { id: None })),
        Refusal::NotRecording
    );
    let region = Target::Region {
        output: DISPLAY.into(),
        x: 1,
        y: 2,
        width: 30,
        height: 40,
    };
    let began = Instant::now();
    let reply = recorder.ask(&Request::Start {
        target: region.clone(),
        pointer: false,
        desktop_sound: false,
        microphone: false,
    });
    assert_eq!(reply, Reply::Started);
    assert_eq!(refusal(recorder.begin(display())), Refusal::AlreadyRecording);
    std::thread::sleep(Duration::from_millis(400));
    let Reply::Status {
        status: State::Recording { target, elapsed_ms, .. },
    } = recorder.ask(&Request::Status)
    else {
        panic!("not recording");
    };
    assert_eq!(target, region);
    assert!(
        (400..=began.elapsed().as_millis() as u64).contains(&elapsed_ms),
        "{elapsed_ms}"
    );
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    assert_eq!(file.ending, Ending::Stopped);
    let states: Vec<_> = std::iter::from_fn(|| match follower.next() {
        Event::State { status: State::Idle } => None,
        event => Some(event),
    })
    .collect();
    let [
        Event::State {
            status: State::Starting { .. },
        },
        Event::State {
            status: State::Recording { .. },
        },
        Event::State { status: State::Saving },
        Event::Saved(told),
    ] = states.as_slice()
    else {
        panic!("{states:?}");
    };
    assert_eq!(*told, file);
    assert_eq!(told.bytes, std::fs::metadata(&told.path).unwrap().len());
    let Seen {
        pointer,
        region,
        window,
        listed,
        ..
    } = recorder.fulcrum.seen();
    assert_eq!((pointer, region, window), (false, Some([1, 2, 30, 40]), false));
    assert!(!listed, "a region needs no list of windows");
    assert_eq!(recorder.files().len(), 1);
    assert_eq!(recorder.ask(&Request::Status), Reply::Status { status: State::Idle });
}

#[test]
fn a_recording_can_follow_the_last_though_fulcrum_still_holds_its_connection() {
    let recorder = Recorder::start(
        Scene {
            turned_away: 3,
            ..SCENE
        },
        Some(STUB),
    );
    for _ in 0..3 {
        assert_eq!(recorder.begin(display()), Reply::Started);
        saved(recorder.ask(&Request::Stop { id: None }));
    }
    assert_eq!(recorder.files().len(), 3);
}

#[test]
fn a_still_screen_is_recorded_for_as_long_as_it_stays() {
    let still = Scene { changes: None, ..SCENE };
    let recorder = Recorder::start(still, Some(STUB));
    let before = Instant::now();
    assert_eq!(recorder.begin(display()), Reply::Started);
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let least = started.elapsed();
    saved(recorder.ask(&Request::Stop { id: None }));
    let most = before.elapsed();
    let bytes = std::fs::metadata(recorder.folder.path().join("tools/frames"))
        .unwrap()
        .len();
    let frame = 320 * 240 * 3 / 2;
    assert_eq!(bytes % frame, 0);
    let frames = (bytes / frame) as f64;
    assert!(
        frames >= least.as_secs_f64() * 60.0 - 2.0 && frames <= most.as_secs_f64() * 60.0 + 1.0,
        "{frames}"
    );
    assert_eq!(recorder.fulcrum.seen().pictures, 1);
}

#[test]
fn what_ends_a_recording_is_told_and_the_file_is_saved() {
    std::thread::scope(|scope| {
        for (target, order, ending) in [
            (display(), Do::Lock, Ending::Locked),
            (window(), Do::Lock, Ending::Locked),
            (window(), Do::CloseWindow, Ending::WindowClosed),
            (display(), Do::RemoveDisplay, Ending::DisplayRemoved),
            (display(), Do::HangUp, Ending::Failed),
        ] {
            scope.spawn(move || {
                let recorder = Recorder::start(SCENE, Some(STUB));
                let mut follower = recorder.follow();
                assert_eq!(recorder.begin(target), Reply::Started);
                recorder.fulcrum.tell(Do::PassingWindow);
                recorder.fulcrum.tell(order);
                let file = follower.until_saved();
                assert_eq!(file.ending, ending, "{order:?}");
                assert!(Path::new(&file.path).is_file());
                assert_eq!(recorder.files().len(), 1);
            });
        }
    });
}

#[test]
fn what_cannot_be_recorded_is_refused_and_leaves_no_file() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    for target in [
        Target::Display {
            output: "TEST-2".into(),
        },
        Target::Window { id: "0x2b".into() },
        Target::Region {
            output: DISPLAY.into(),
            x: -1,
            y: 0,
            width: 10,
            height: 10,
        },
    ] {
        assert_eq!(refusal(recorder.begin(target)), Refusal::NoTarget);
    }
    let locked = Recorder::start(Scene { locked: true, ..SCENE }, Some(STUB));
    assert_eq!(refusal(locked.begin(display())), Refusal::Locked);
    let broken = Recorder::start(SCENE, Some("exit 1\n"));
    assert_eq!(refusal(broken.begin(display())), Refusal::Unavailable);
    for recorder in [recorder, locked, broken] {
        assert_eq!(recorder.ask(&Request::Status), Reply::Status { status: State::Idle });
        assert!(recorder.files().is_empty(), "{:?}", recorder.files());
    }
}

#[test]
fn a_request_it_cannot_read_is_refused() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let socket = recorder.folder.path().join("person/socket");
    let long = "x".repeat(MAX_LINE + 1);
    for request in [serde_json::json!({"op": "rewind"}), serde_json::json!(long)] {
        let reply = line_exchange_with_timeouts(&socket, &request, MAX_LINE, WAIT, WAIT).unwrap();
        assert_eq!(refusal(reply), Refusal::BadRequest);
    }
}

#[test]
fn a_finished_recording_is_ordinary_h264_at_sixty_frames_a_second() {
    if !installed(&["ffmpeg", "ffprobe"]) {
        return;
    }
    let recorder = Recorder::start(SCENE, None);
    assert_eq!(recorder.begin(window()), Reply::Started);
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(700));
    recorder.fulcrum.tell(Do::Resize(200, 400));
    std::thread::sleep(Duration::from_millis(800));
    let least = started.elapsed().as_secs_f64();
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    let video = probe(&file.path);
    for (name, value) in [
        ("codec_name", "h264"),
        ("profile", "High"),
        ("pix_fmt", "yuv420p"),
        ("width", "320"),
        ("height", "240"),
        ("avg_frame_rate", "60/1"),
        ("color_space", "bt709"),
        ("color_transfer", "bt709"),
        ("color_primaries", "bt709"),
        ("color_range", "tv"),
    ] {
        assert_eq!(video[name], value, "{name}");
    }
    let duration: f64 = video["duration"].parse().unwrap();
    let frames: f64 = video["nb_read_frames"].parse().unwrap();
    assert!(
        (duration - frames / 60.0).abs() < 0.001,
        "{frames} frames in {duration} s"
    );
    assert!(
        duration >= least - 0.05 && duration <= least + 0.5,
        "{duration} of {least}"
    );
    assert!(index_is_first(&file.path));
    assert!(recorder.fulcrum.seen().window && recorder.fulcrum.seen().pointer);
    assert_eq!(recorder.files().len(), 1);
}

#[test]
fn a_killed_recorder_leaves_footage_that_its_next_run_saves() {
    let Some(mut recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(1500));
    recorder.signal(Signal::SIGKILL);
    let [draft] = recorder.files().try_into().unwrap();
    let draft = recorder.videos().join(draft);
    let until = Instant::now() + WAIT;
    while std::fs::read(&draft)
        .unwrap()
        .windows(4)
        .filter(|word| word == b"moof")
        .count()
        < 2
    {
        assert!(Instant::now() < until, "the encoder never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = probe(draft.to_str().unwrap());
    assert!(left["nb_read_frames"].parse::<u32>().unwrap() >= 60, "{left:?}");
    recorder.child = Recorder::spawn(recorder.folder.path(), &recorder.fulcrum);
    while recorder.files().iter().any(|name| name.starts_with('.')) || recorder.files().is_empty() {
        assert!(Instant::now() < until, "nothing was saved");
        std::thread::sleep(Duration::from_millis(10));
    }
    let [name] = recorder.files().try_into().unwrap();
    let path = recorder.videos().join(name);
    let video = probe(path.to_str().unwrap());
    assert!(video["duration"].parse::<f64>().unwrap() >= 1.0, "{video:?}");
    assert!(index_is_first(path.to_str().unwrap()));
}

#[test]
fn a_request_for_a_recording_of_a_killed_recorder_reaches_none_of_its_next_run() {
    let mut recorder = Recorder::start(SCENE, Some(STUB));
    let begun = |recorder: &Recorder| {
        let until = Instant::now() + WAIT;
        while recorder.begin(display()) != Reply::Started {
            assert!(Instant::now() < until, "nothing records");
            std::thread::sleep(Duration::from_millis(10));
        }
        let State::Recording { id, .. } = recorder.status() else {
            panic!("not recording");
        };
        id
    };
    let before = begun(&recorder);
    recorder.signal(Signal::SIGKILL);
    recorder.child = Recorder::spawn(recorder.folder.path(), &recorder.fulcrum);
    let after = begun(&recorder);
    assert_ne!(before, after);
    let stale = recorder.ask(&Request::Discard { id: Some(before) });
    assert_eq!(refusal(stale), Refusal::NotRecording);
    assert!(matches!(recorder.status(), State::Recording { id, .. } if id == after));
}

#[test]
fn a_recorder_told_to_end_saves_first_and_in_time() {
    let Some(mut recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(500));
    let asked = Instant::now();
    recorder.signal(Signal::SIGTERM);
    assert!(asked.elapsed() < Duration::from_secs(7), "{:?}", asked.elapsed());
    let file = follower.until_saved();
    assert_eq!(file.ending, Ending::Interrupted);
    assert!(probe(&file.path)["duration"].parse::<f64>().unwrap() >= 0.4);
    assert_eq!(recorder.files().len(), 1);
    assert!(!recorder.folder.path().join("surface").exists());
}

#[test]
fn a_recorder_told_to_end_saves_in_time_though_ffmpeg_never_ends() {
    let mut recorder = Recorder::start(SCENE, Some(ENDLESS));
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    let asked = Instant::now();
    recorder.signal(Signal::SIGTERM);
    assert!(asked.elapsed() < Duration::from_secs(7), "{:?}", asked.elapsed());
    let [name] = recorder.files().try_into().unwrap();
    let file = follower.until_saved();
    assert_eq!(file.ending, Ending::Interrupted);
    assert!(file.path.ends_with(&name), "{name} is not {file:?}");
}

#[test]
fn an_encoder_that_cannot_open_and_stays_does_not_hold_up_the_next() {
    let stays = STUB.replace(
        "echo tried >> \"$here/gpu\"; exit 1",
        "echo cannot open >&2; exec sleep 60",
    );
    let larger_than_a_pipe = Scene {
        size: (1280, 960),
        ..SCENE
    };
    let recorder = Recorder::start(larger_than_a_pipe, Some(&stays));
    let asked = Instant::now();
    assert_eq!(recorder.begin(display()), Reply::Started);
    let took = asked.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn an_encoder_that_dies_leaves_what_it_wrote() {
    let dies = STUB.replace("cat > \"$here/frames\"", "head -c 2000000 > \"$here/frames\"");
    let recorder = Recorder::start(SCENE, Some(&dies));
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    assert_eq!(follower.until_saved().ending, Ending::Failed);
}

#[test]
fn an_encoder_gone_after_the_head_of_the_file_gives_way_to_the_next() {
    let gone = format!("{HEAD}; head -c 115200 > /dev/null; sleep 0.1; exit 1");
    assert_eq!(starts_and_tries(&gone, Duration::from_millis(1500)), (3, 2));
}

#[test]
fn an_encoder_that_writes_nothing_until_its_input_ends_gives_way_to_the_next() {
    let drains = format!("case \"$*\" in *vaapi*) exit 1 ;; esac; {HEAD}; cat > /dev/null; {FRAGMENT}; exit 0");
    assert_eq!(starts_and_tries(&drains, Duration::from_millis(6500)), (2, 2));
}

#[test]
fn an_encoder_that_is_slow_to_its_first_fragment_is_kept() {
    let slow = format!(
        "{HEAD}; for i in 1 2 3 4 5 6 7 8 9 10 11 12; do head -c 2304000 > /dev/null; sleep 0.5; done; \
         {FRAGMENT}; cat > /dev/null; exit 0"
    );
    assert_eq!(starts_and_tries(&slow, Duration::from_millis(7000)), (1, 1));
}

#[test]
fn the_last_encoder_is_never_given_up() {
    assert_eq!(starts_and_tries("exit 1", Duration::from_millis(6500)), (1, 2));
}

#[test]
fn a_stop_before_the_first_frame_ends_the_encoder_and_starts_no_other() {
    let silent = "echo \"$*\" >> \"$(dirname \"$0\")/tried\"\nexec sleep 60\n";
    let recorder = Recorder::start(SCENE, Some(silent));
    let tried = recorder.folder.path().join("tools/tried");
    std::thread::scope(|scope| {
        let start = scope.spawn(|| recorder.begin(display()));
        while !tried.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let asked = Instant::now();
        assert_eq!(
            refusal(recorder.ask(&Request::Stop { id: None })),
            Refusal::NotRecording
        );
        assert_eq!(refusal(start.join().unwrap()), Refusal::Unavailable);
        assert!(asked.elapsed() < Duration::from_secs(2), "{:?}", asked.elapsed());
    });
    assert_eq!(std::fs::read_to_string(tried).unwrap().lines().count(), 1);
    assert!(recorder.files().is_empty());
}

#[test]
fn an_encoder_stuck_in_the_middle_of_a_frame_holds_up_neither_stop_nor_the_end_of_the_service() {
    let scene = Scene {
        size: (1280, 960),
        ..SCENE
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let recorder = Recorder::start(scene, Some(STUCK));
            assert_eq!(recorder.begin(display()), Reply::Started);
            std::thread::sleep(Duration::from_millis(500));
            recorder.fulcrum.tell(Do::Resize(640, 480));
            std::thread::sleep(Duration::from_millis(200));
            let asked = Instant::now();
            saved(recorder.ask(&Request::Stop { id: None }));
            assert!(asked.elapsed() < Duration::from_secs(10), "{:?}", asked.elapsed());
        });
        scope.spawn(|| {
            let mut recorder = Recorder::start(scene, Some(STUCK));
            assert_eq!(recorder.begin(display()), Reply::Started);
            std::thread::sleep(Duration::from_millis(500));
            recorder.fulcrum.tell(Do::Resize(640, 480));
            std::thread::sleep(Duration::from_millis(200));
            recorder.signal(Signal::SIGTERM);
            let [name] = recorder.files().try_into().unwrap();
            assert!(!name.starts_with('.'), "{name}");
        });
    });
}
