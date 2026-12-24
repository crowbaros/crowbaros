// SPDX-License-Identifier: MIT
//! Sound, pauses and Discard, with a stand-in for PipeWire's recorder that
//! plays a tone for each source.

use super::fulcrum::Do;
use super::program::{Recorder, SCENE, STUB, WAIT, display, probe, refusal, saved};
use super::tools::ENDLESS;
use crowbar_protocol::recorder::{Event, Refusal, Reply, Request, Source, State};
use nix::sys::signal::Signal;
use std::process::Command;
use std::time::{Duration, Instant};

const DESKTOP: f64 = 500.0;
const MICROPHONE: f64 = 2000.0;
const HERTZ: usize = 48_000;
/// Parts of a second a tone is looked for in, short enough for one that is
/// stretched a little to keep step.
const PARTS: usize = 50;
const PART: usize = HERTZ / PARTS;

/// The left channel of a video's sound.
fn sound(path: &str) -> Vec<f32> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i", path, "-map", "0:a", "-ac", "2"])
        .args(["-f", "f32le", "-ar", &HERTZ.to_string(), "-"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    output
        .stdout
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&[a, b, c, d, ..]| f32::from_le_bytes([a, b, c, d]))
        .collect()
}

/// How loud a tone is in each part.
fn tone(sound: &[f32], frequency: f64) -> Vec<f64> {
    sound
        .as_chunks::<PART>()
        .0
        .iter()
        .map(|part| {
            let turn = std::f64::consts::TAU * frequency / HERTZ as f64;
            let (mut across, mut along) = (0.0, 0.0);
            for (index, sample) in part.iter().enumerate() {
                let (sin, cos) = (turn * index as f64).sin_cos();
                across += f64::from(*sample) * sin;
                along += f64::from(*sample) * cos;
            }
            2.0 * across.hypot(along) / PART as f64
        })
        .collect()
}

fn heard_in(tones: &[f64]) -> usize {
    tones.iter().filter(|loud| **loud > 0.05).count()
}

fn sources(state: &State) -> (Source, Source) {
    match state {
        State::Recording {
            desktop_sound,
            microphone,
            ..
        } => (*desktop_sound, *microphone),
        other => panic!("{other:?}"),
    }
}

/// How long the picture is, by itself.
fn length(path: &str) -> f64 {
    probe(path)["nb_read_frames"].parse::<f64>().unwrap() / 60.0
}

#[test]
fn both_sources_are_in_one_track_as_long_as_the_picture() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop", "microphone"]);
    assert_eq!(recorder.begin_with_sound(display(), true, true), Reply::Started);
    recorder.until(|_| recorder.listens_to("desktop") && recorder.listens_to("microphone"));
    let listened = Instant::now();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(sources(&recorder.status()), (Source::On, Source::On));
    let least = listened.elapsed().as_secs_f64() * PARTS as f64 - PARTS as f64 / 2.0;
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    assert!(!recorder.listens_to("desktop") && !recorder.listens_to("microphone"));
    let sound = sound(&file.path);
    let seconds = sound.len() as f64 / HERTZ as f64;
    let long = length(&file.path);
    assert!((seconds - long).abs() < 0.05, "{seconds} of {long}");
    let past = sound.iter().filter(|sample| sample.abs() >= 1.0).count();
    assert!(past < sound.len() / 1000, "{past} samples clip");
    for frequency in [DESKTOP, MICROPHONE] {
        let tones = tone(&sound, frequency);
        assert!(heard_in(&tones) as f64 >= least, "{frequency}: {least} of {tones:?}");
    }
}

#[test]
fn a_recording_that_never_listened_has_no_sound_track_and_starts_no_listener() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop", "microphone"]);
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(600));
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    let streams = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            &file.path,
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(streams.stdout).unwrap().trim(), "video");
    for name in ["heard-desktop", "heard-microphone"] {
        assert!(!recorder.folder.path().join("tools").join(name).exists());
    }
}

#[test]
fn a_pause_is_in_neither_the_video_nor_the_time_and_lets_go_of_the_microphone() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop", "microphone"]);
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin_with_sound(display(), true, true), Reply::Started);
    let began = Instant::now();
    std::thread::sleep(Duration::from_millis(1200));
    let least = began.elapsed();
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    let most = began.elapsed();
    assert!(!recorder.listens_to("microphone") && !recorder.listens_to("desktop"));
    let pictures = recorder.fulcrum.seen().pictures;
    let State::Recording {
        elapsed_ms: before,
        paused: true,
        ..
    } = recorder.status()
    else {
        panic!("not paused");
    };
    std::thread::sleep(Duration::from_millis(1500));
    let State::Recording { elapsed_ms: after, .. } = recorder.status() else {
        panic!("not recording");
    };
    assert_eq!(before, after);
    assert_eq!(recorder.fulcrum.seen().pictures, pictures);
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    let resumed = Instant::now();
    std::thread::sleep(Duration::from_millis(1200));
    let least = (least + resumed.elapsed()).as_secs_f64();
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    let most = (most + resumed.elapsed()).as_secs_f64();
    let long = length(&file.path);
    assert!(
        long > least - 0.2 && long < most + 0.1,
        "{long} is not {least} to {most}"
    );
    let sound = sound(&file.path);
    let seconds = sound.len() as f64 / HERTZ as f64;
    assert!((seconds - long).abs() < 0.05, "{seconds} of {long}");
    let told = std::iter::from_fn(|| Some(follower.next()))
        .take_while(|event| !matches!(event, Event::Saved(_)))
        .filter(|event| {
            matches!(
                event,
                Event::State {
                    status: State::Recording { paused: true, .. }
                }
            )
        })
        .count();
    assert!(told >= 1);
}

#[test]
fn a_lost_microphone_stays_lost_until_it_is_turned_on_again() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop"]);
    assert_eq!(recorder.begin_with_sound(display(), true, true), Reply::Started);
    recorder.until(|state| matches!(state, State::Recording { .. }) && sources(state) == (Source::On, Source::Lost));
    recorder.hears(&["microphone"]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(sources(&recorder.status()).1, Source::Lost);
    assert_eq!(
        recorder.ask(&Request::Microphone { id: None, on: true }),
        Reply::Changed
    );
    recorder.until(|state| sources(state) == (Source::On, Source::On));
    std::thread::sleep(Duration::from_millis(700));
    recorder.loses("microphone");
    recorder.until(|state| sources(state) == (Source::On, Source::Lost));
    assert_eq!(
        recorder.ask(&Request::Microphone { id: None, on: false }),
        Reply::Changed
    );
    assert_eq!(sources(&recorder.status()), (Source::On, Source::Off));
    recorder.loses("desktop");
    recorder.until(|state| sources(state).0 == Source::Lost);
    recorder.hears(&["desktop"]);
    recorder.until(|state| sources(state).0 == Source::On);
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    let tones = tone(&sound(&file.path), MICROPHONE);
    assert!(
        (PARTS / 5..tones.len() - PARTS / 5).contains(&heard_in(&tones)),
        "{tones:?}"
    );
}

#[test]
fn a_discard_puts_the_file_in_the_trash_and_only_for_the_recording_it_names() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    assert_eq!(recorder.begin(display()), Reply::Started);
    let State::Recording { id, .. } = recorder.status() else {
        panic!("not recording");
    };
    std::thread::sleep(Duration::from_millis(700));
    for request in [
        Request::Discard { id: Some(id + 1) },
        Request::Stop { id: Some(id + 1) },
        Request::Pause { id: Some(id + 1) },
    ] {
        assert_eq!(refusal(recorder.ask(&request)), Refusal::NotRecording);
    }
    assert_eq!(recorder.ask(&Request::Discard { id: Some(id) }), Reply::Discarded);
    assert_eq!(recorder.status(), State::Idle);
    assert!(recorder.files().is_empty(), "{:?}", recorder.files());
    let trash = recorder.folder.path().join(".local/share/Trash/files");
    assert_eq!(std::fs::read_dir(trash).unwrap().count(), 1);
}

#[test]
fn a_lock_lets_go_of_the_microphone_before_its_session_ends() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop", "microphone"]);
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin_with_sound(display(), true, true), Reply::Started);
    recorder.until(|state| matches!(state, State::Recording { .. }));
    recorder.until(|_| recorder.listens_to("microphone"));
    recorder.fulcrum.tell(Do::Lock);
    let until = Instant::now() + WAIT;
    while !recorder.fulcrum.seen().session_ended {
        assert!(Instant::now() < until, "the session goes on");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!recorder.fulcrum.seen().heard_to_the_end);
    follower.until_saved();
}

#[test]
fn a_recorder_killed_as_it_finishes_leaves_the_recording_for_its_next_run() {
    let mut recorder = Recorder::start(
        SCENE,
        Some(
            &ENDLESS
                .replace(
                    "exec sleep 60 ;;",
                    "touch \"$(dirname \"$0\")/finishing\"; exec sleep 60 ;;",
                )
                .replace("cat > /dev/null\nexec sleep 60", "cat > /dev/null")
                .replace("exec sleep 60 ;;", "exec sleep 5 ;;"),
        ),
    );
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(300));
    let tools = recorder.folder.path().join("tools");
    std::thread::scope(|scope| {
        let socket = recorder.folder.path().join("person/socket");
        scope.spawn(move || {
            let stop = Request::Stop { id: None };
            let _: Result<Reply, _> = crowbar_ipc::line::line_exchange_with_timeouts(
                &socket,
                &stop,
                crowbar_protocol::recorder::MAX_LINE,
                WAIT,
                WAIT,
            );
        });
        let until = Instant::now() + WAIT;
        while !tools.join("finishing").exists() {
            assert!(Instant::now() < until, "it never finishes");
            std::thread::sleep(Duration::from_millis(5));
        }
        recorder.signal(Signal::SIGKILL);
    });
    assert!(
        recorder.files().iter().all(|name| name.starts_with('.')),
        "{:?}",
        recorder.files()
    );
    std::fs::write(tools.join("ffmpeg"), format!("#!/bin/sh\n{STUB}")).unwrap();
    recorder.child = Recorder::spawn(recorder.folder.path(), &recorder.fulcrum);
    let until = Instant::now() + WAIT;
    while !matches!(recorder.files().as_slice(), [name] if name.starts_with("recording-")) {
        assert!(Instant::now() < until, "{:?}", recorder.files());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_resume_stays_with_the_microphone_it_was_turned_on_with() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    let heard = || std::fs::read_to_string(recorder.folder.path().join("tools/heard-microphone")).unwrap_or_default();
    assert_eq!(recorder.begin_with_sound(display(), false, true), Reply::Started);
    recorder.until(|_| heard().lines().count() == 1);
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    recorder.defaults_to("second");
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    recorder.until(|_| heard().lines().count() == 2);
    assert!(
        heard().lines().all(|asked| asked.contains("--target first ")),
        "{}",
        heard()
    );
    for on in [false, true] {
        assert_eq!(recorder.ask(&Request::Microphone { id: None, on }), Reply::Changed);
    }
    recorder.until(|_| heard().lines().count() == 3);
    assert!(
        heard().lines().last().unwrap().contains("--target second "),
        "{}",
        heard()
    );
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn what_was_heard_before_a_pause_and_a_stop_is_kept() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop"]);
    assert_eq!(recorder.begin_with_sound(display(), true, false), Reply::Started);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    let tones = tone(&sound(&file.path), DESKTOP);
    let end = &tones[tones.len() - 6..tones.len() - 2];
    assert!(end.iter().all(|loud| *loud > 0.05), "{tones:?}");
}

#[test]
fn nothing_is_heard_before_the_recording_has_started() {
    let script = "case \"$*\" in *\"-c:v copy\"*) exit 1 ;; *h264_nvenc*|*h264_vaapi*) exit 1 ;; esac\n\
        ls \"$(dirname \"$0\")\" > \"$(dirname \"$0\")/seen\"; sleep 0.6; ls \"$(dirname \"$0\")\" >> \"$(dirname \"$0\")/seen\"\n\
        printf '\\000\\000\\000\\010ftyp\\000\\000\\000\\010moov\\000\\000\\000\\010moof\\000\\000\\000\\010mdat'\ncat > /dev/null\n";
    let recorder = Recorder::start(SCENE, Some(script));
    recorder.hears(&["desktop", "microphone"]);
    assert_eq!(recorder.begin_with_sound(display(), true, true), Reply::Started);
    let tools = recorder.folder.path().join("tools");
    let until = Instant::now() + WAIT;
    while !tools.join("heard-microphone").exists() {
        assert!(Instant::now() < until, "the microphone is never heard");
        std::thread::sleep(Duration::from_millis(5));
    }
    saved(recorder.ask(&Request::Stop { id: None }));
    let seen = std::fs::read_to_string(tools.join("seen")).unwrap();
    assert!(seen.contains("pw-record") && !seen.contains("heard-"), "{seen}");
}

#[test]
fn a_microphone_turned_on_in_a_pause_is_the_one_that_was_the_default_then() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    let heard = || std::fs::read_to_string(recorder.folder.path().join("tools/heard-microphone")).unwrap_or_default();
    assert_eq!(recorder.begin(display()), Reply::Started);
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    assert_eq!(
        recorder.ask(&Request::Microphone { id: None, on: true }),
        Reply::Changed
    );
    assert!(heard().is_empty(), "it is heard in a pause");
    recorder.defaults_to("second");
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    recorder.until(|_| heard().lines().count() == 1);
    assert!(heard().contains("--target first "), "{}", heard());
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_slow_answer_about_the_microphone_holds_up_neither_a_lock_nor_a_stop() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    let tools = recorder.folder.path().join("tools");
    recorder.takes_to_name_the_microphone("1.5");
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::scope(|scope| {
        let turned = scope.spawn(|| recorder.ask(&Request::Microphone { id: None, on: true }));
        let until = Instant::now() + WAIT;
        while !tools.join("asked").exists() {
            assert!(Instant::now() < until, "nobody asks which microphone it is");
            std::thread::sleep(Duration::from_millis(2));
        }
        recorder.fulcrum.tell(Do::Lock);
        while !recorder.fulcrum.seen().session_ended {
            assert!(Instant::now() < until, "the session goes on");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!tools.join("answered").exists(), "the lock waits for it");
        assert_eq!(refusal(turned.join().unwrap()), Refusal::NotRecording);
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(!tools.join("heard-microphone").exists());
}

#[test]
fn an_encoder_that_dies_leaves_no_source_held_while_the_file_is_finished() {
    if !super::tools::installed(&["ffmpeg"]) {
        return;
    }
    let script = "case \"$*\" in *\"-c:v copy\"*) exec sleep 3 ;; *h264_nvenc*|*h264_vaapi*) exit 1 ;; esac\n\
        printf '\\000\\000\\000\\010ftyp\\000\\000\\000\\010moov\\000\\000\\000\\010moof\\000\\000\\000\\010mdat'\n\
        head -c 9000000 > /dev/null; exit 1\n";
    let recorder = Recorder::start(SCENE, Some(script));
    recorder.hears(&["desktop", "microphone"]);
    assert_eq!(recorder.begin_with_sound(display(), true, true), Reply::Started);
    recorder.until(|_| recorder.listens_to("microphone"));
    recorder.until(|state| *state == State::Saving);
    assert!(!recorder.listens_to("microphone") && !recorder.listens_to("desktop"));
    assert!(!recorder.fulcrum.seen().heard_to_the_end);
    recorder.until(|state| *state == State::Idle);
}

#[test]
fn the_last_word_on_the_microphone_stands_though_an_earlier_one_is_slower() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    recorder.names_the_microphone_once_told();
    let tools = recorder.folder.path().join("tools");
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::scope(|scope| {
        let on = scope.spawn(|| recorder.ask(&Request::Microphone { id: None, on: true }));
        let until = Instant::now() + WAIT;
        while !tools.join("asked").exists() {
            assert!(Instant::now() < until, "nobody asks which microphone it is");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            recorder.ask(&Request::Microphone { id: None, on: false }),
            Reply::Changed
        );
        std::fs::write(tools.join("answer"), "").unwrap();
        assert_eq!(on.join().unwrap(), Reply::Changed);
    });
    assert_eq!(sources(&recorder.status()).1, Source::Off);
    assert!(!tools.join("heard-microphone").exists());
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_microphone_that_is_off_is_not_heard_once_that_is_answered() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    recorder.takes_to_name_the_microphone("0.02");
    let tools = recorder.folder.path().join("tools");
    assert_eq!(recorder.begin(display()), Reply::Started);
    for wait in [0, 5, 15, 20, 22, 25, 30, 40, 60, 80, 100, 120] {
        std::thread::scope(|scope| {
            let _ = std::fs::remove_file(tools.join("asked"));
            let on = scope.spawn(|| recorder.ask(&Request::Microphone { id: None, on: true }));
            let until = Instant::now() + WAIT;
            while !tools.join("asked").exists() {
                assert!(Instant::now() < until, "nobody asks which microphone it is");
                std::thread::yield_now();
            }
            std::thread::sleep(Duration::from_millis(wait));
            assert_eq!(
                recorder.ask(&Request::Microphone { id: None, on: false }),
                Reply::Changed
            );
            let opened = || std::fs::read_to_string(tools.join("heard-microphone")).unwrap_or_default();
            assert!(!recorder.listens_to("microphone"), "after {wait} ms");
            let before = opened();
            std::thread::sleep(Duration::from_millis(80));
            assert_eq!(opened(), before, "after {wait} ms");
            on.join().unwrap();
        });
        assert_eq!(sources(&recorder.status()).1, Source::Off, "after {wait} ms");
    }
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_start_is_there_to_be_stopped_while_its_microphone_is_looked_up() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    recorder.takes_to_name_the_microphone("1.5");
    let tools = recorder.folder.path().join("tools");
    std::thread::scope(|scope| {
        let start = scope.spawn(|| recorder.begin_with_sound(display(), false, true));
        let until = Instant::now() + WAIT;
        while !tools.join("asked").exists() {
            assert!(Instant::now() < until, "nobody asks which microphone it is");
            std::thread::sleep(Duration::from_millis(2));
        }
        let State::Starting { id, .. } = recorder.status() else {
            panic!("not starting");
        };
        assert_eq!(refusal(recorder.begin(display())), Refusal::AlreadyRecording);
        assert_eq!(
            refusal(recorder.ask(&Request::Stop { id: Some(id) })),
            Refusal::NotRecording
        );
        assert_eq!(refusal(start.join().unwrap()), Refusal::Unavailable);
    });
    assert!(!tools.join("heard-microphone").exists() && recorder.files().is_empty());
}

#[test]
fn desktop_sound_that_stops_coming_is_looked_for_again() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["desktop"]);
    let program = recorder.folder.path().join("tools/pw-record");
    let sound = std::fs::read_to_string(&program).unwrap();
    std::fs::write(&program, "#!/bin/sh\nexec sleep 60\n").unwrap();
    assert_eq!(recorder.begin_with_sound(display(), true, false), Reply::Started);
    recorder.until(|state| matches!(state, State::Recording { .. }) && sources(state).0 == Source::Lost);
    std::fs::write(&program, sound).unwrap();
    recorder.until(|state| sources(state).0 == Source::On);
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_pause_and_a_resume_right_behind_it_are_both_answered() {
    let Some(recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    assert_eq!(recorder.begin(display()), Reply::Started);
    for _ in 0..12 {
        std::thread::scope(|scope| {
            let pause = scope.spawn(|| recorder.ask(&Request::Pause { id: None }));
            std::thread::sleep(Duration::from_millis(1));
            assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
            assert_eq!(pause.join().unwrap(), Reply::Changed);
        });
        assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    }
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_listener_that_hears_nothing_goes_with_a_killed_recorder() {
    let Some(mut recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    recorder.hears(&["microphone"]);
    let tools = recorder.folder.path().join("tools");
    let silent = "#!/bin/sh\necho $$ > ${0%/*}/silent\nexec sleep 60\n";
    std::fs::write(tools.join("pw-record"), silent).unwrap();
    assert_eq!(recorder.begin_with_sound(display(), false, true), Reply::Started);
    let until = Instant::now() + WAIT;
    let command = loop {
        let listener = std::fs::read_to_string(tools.join("silent")).unwrap_or_default();
        if !listener.trim().is_empty() {
            break format!("/proc/{}/cmdline", listener.trim());
        }
        assert!(Instant::now() < until, "nothing listens");
        std::thread::sleep(Duration::from_millis(5));
    };
    let runs = || std::fs::read(&command).is_ok_and(|command| command.starts_with(b"sleep"));
    while !runs() {
        assert!(Instant::now() < until, "nothing listens");
        std::thread::sleep(Duration::from_millis(1));
    }
    recorder.signal(Signal::SIGKILL);
    while runs() {
        assert!(Instant::now() < until, "it listens on");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_moment_with_no_default_microphone_is_not_taken_for_none() {
    if !super::tools::installed(&["ffmpeg"]) {
        return;
    }
    let recorder = Recorder::start(SCENE, Some(STUB));
    recorder.hears(&["microphone"]);
    let heard = |recorder: &Recorder| {
        let state = recorder.until(|state| {
            matches!(state, State::Recording { .. })
                && (sources(state).1 == Source::Lost || recorder.listens_to("microphone"))
        });
        sources(&state).1
    };
    for (times, wanted) in [(3, Source::On), (1000, Source::Lost)] {
        recorder.names_no_microphone(times);
        assert_eq!(recorder.begin_with_sound(display(), false, true), Reply::Started);
        assert_eq!(heard(&recorder), wanted, "after naming none {times} times");
        saved(recorder.ask(&Request::Stop { id: None }));
    }
}
