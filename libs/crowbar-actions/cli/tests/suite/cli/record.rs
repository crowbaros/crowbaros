// SPDX-License-Identifier: MIT

use super::{TempHome, Value};
use crowbar_actions::fulcrum;
use crowbar_ipc::line::{read_bounded_line, write_json_line};
use crowbar_protocol::recorder::{Ending, MAX_LINE, Refusal, Reply, Request, SOCKET_ENV, Saved, Source, State, Target};
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::process::Output;

/// Runs the command against a recorder that expects `request`, and gives it
/// `reply`.
fn exchange(home: &TempHome, args: &[&str], request: &Request, reply: &Reply) -> Output {
    let path = home.root.join("recorder");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    std::thread::scope(|scope| {
        let served = scope.spawn(|| {
            let (mut stream, _) = listener.accept().unwrap();
            let line = read_bounded_line(&stream, MAX_LINE).unwrap();
            write_json_line(&mut stream, reply).unwrap();
            serde_json::from_str::<Request>(&line).unwrap()
        });
        let output = home.run_with_env(args, None, &[(SOCKET_ENV, path.to_str().unwrap())]);
        if output.status.code() == Some(2) && !served.is_finished() {
            let _ = std::os::unix::net::UnixStream::connect(&path);
        }
        assert_eq!(&served.join().unwrap(), request, "{args:?}: {output:?}");
        output
    })
}

fn text(output: &Output) -> String {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn a_start_names_its_target_and_whether_the_pointer_is_recorded() {
    let home = TempHome::new("record-start");
    let region = Target::Region {
        output: "DP-1".into(),
        x: 10,
        y: 0,
        width: 640,
        height: 480,
    };
    let display = Target::Display { output: "DP-1".into() };
    let window = Target::Window { id: "0x2a".into() };
    for (args, target, pointer, said) in [
        (vec!["--display", "DP-1"], display, true, "Recording DP-1."),
        (
            vec!["--window=0x2a", "--no-pointer"],
            window,
            false,
            "Recording window 0x2a.",
        ),
        (
            vec!["--region", "DP-1:10,0,640x480"],
            region,
            true,
            "Recording 640x480 at 10,0 on DP-1.",
        ),
    ] {
        let request = Request::Start {
            target: target.clone(),
            pointer,
            desktop_sound: true,
            microphone: false,
        };
        let args = [vec!["record", "start"], args].concat();
        let shown = text(&exchange(&home, &args, &request, &Reply::Started));
        assert!(
            shown.starts_with(said) && shown.contains("crowbar record stop"),
            "{shown}"
        );
        let json = [args, vec!["--json"]].concat();
        let answer: Value = serde_json::from_str(&text(&exchange(&home, &json, &request, &Reply::Started))).unwrap();
        assert_eq!(answer, serde_json::json!({ "target": target }));
    }
}

#[test]
fn a_stop_says_where_the_file_is_and_a_status_what_is_recorded() {
    let home = TempHome::new("record-stop");
    let path = "/home/p/Videos/Recordings/recording-20261221-120000.mp4";
    let saved = |ending| {
        Reply::Saved(Saved {
            path: path.into(),
            bytes: 1_500_000,
            ending,
        })
    };
    let stop = |ending| {
        text(&exchange(
            &home,
            &["record", "stop"],
            &Request::Stop { id: None },
            &saved(ending),
        ))
    };
    assert_eq!(stop(Ending::Stopped).trim(), format!("Saved {path}"));
    assert!(stop(Ending::Locked).contains("because the desktop locked"));
    let status = State::Recording {
        target: Target::Display { output: "DP-1".into() },
        elapsed_ms: 83_400,
        id: 1,
        paused: false,
        desktop_sound: Source::On,
        microphone: Source::Lost,
        camera: Source::On,
        thread: None,
    };
    let idle = Reply::Status { status: State::Idle };
    let json = text(&exchange(
        &home,
        &["record", "status", "--json"],
        &Request::Status,
        &idle,
    ));
    assert!(
        json.contains(r#""state": "idle""#),
        "the suspend hook looks for it: {json}"
    );
    let agents = State::Recording {
        id: 1,
        target: Target::Window { id: "0x2a".into() },
        elapsed_ms: 5_000,
        paused: false,
        desktop_sound: Source::Off,
        microphone: Source::On,
        camera: crowbar_protocol::recorder::Source::Off,
        thread: Some("t-0123456789ab".into()),
    };
    assert!(stop(Ending::PersonStopped).starts_with("Saved the Agent's recording: "));
    for (status, said) in [
        (
            agents,
            "Recording window 0x2a for 0:05.\nThe Agent records it, for thread t-0123456789ab.\nSound: microphone.",
        ),
        (
            status,
            "Recording DP-1 for 1:23.\nSound: desktop sound, microphone (lost).\nCamera: on.",
        ),
        (State::Idle, "Nothing is being recorded."),
    ] {
        let reply = Reply::Status { status };
        assert_eq!(
            text(&exchange(&home, &["record", "status"], &Request::Status, &reply)).trim(),
            said
        );
    }
}

#[test]
fn each_refusal_has_its_exit_code_and_the_recorders_words() {
    let home = TempHome::new("record-refused");
    for (refusal, code) in [
        (Refusal::AlreadyRecording, 3),
        (Refusal::NotRecording, 3),
        (Refusal::NoTarget, 2),
        (Refusal::BadRequest, 2),
        (Refusal::Locked, 4),
        (Refusal::LowDisk, 4),
        (Refusal::Unavailable, 4),
        (Refusal::Thread, 5),
    ] {
        let message = format!("Refused: {refusal:?}.");
        let reply = Reply::Refused {
            refusal,
            message: message.clone(),
        };
        let output = exchange(
            &home,
            &["record", "stop", "--json"],
            &Request::Stop { id: None },
            &reply,
        );
        assert_eq!(output.status.code(), Some(code), "{refusal:?}");
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["message"], message);
    }
}

#[test]
fn a_start_with_no_target_records_the_only_display_and_asks_when_there_are_more() {
    let home = TempHome::new("record-displays");
    let bridge = home.root.join("bridge");
    let recorder = home.root.join("recorder");
    let env = [
        (fulcrum::SOCKET_ENV, bridge.to_str().unwrap()),
        (SOCKET_ENV, recorder.to_str().unwrap()),
    ];
    let output = |name: &str| {
        format!(
            r#"{{"name":"{name}","identity":"A","width":800,"height":600,"refresh":60000,"x":0,"y":0,"scale":120,"modes":[]}}"#
        )
    };
    let displays = UnixListener::bind(&bridge).unwrap();
    let with_displays = |names: &[&str]| {
        let listed: Vec<_> = names.iter().map(|name| output(name)).collect();
        let reply = format!("{{\"reply\":\"outputs\",\"outputs\":[{}]}}\n", listed.join(","));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (mut stream, _) = displays.accept().unwrap();
                read_bounded_line(&stream, MAX_LINE).unwrap();
                stream.write_all(reply.as_bytes()).unwrap();
            });
            home.run_with_env(&["record", "start"], None, &env)
        })
    };
    let several = with_displays(&["DP-1", "HDMI-A-1"]);
    assert_eq!(several.status.code(), Some(2));
    let said = String::from_utf8(several.stderr).unwrap();
    assert!(said.contains("DP-1, HDMI-A-1") && said.contains("region"), "{said}");
    assert_eq!(with_displays(&[]).status.code(), Some(4));
    let listener = UnixListener::bind(&recorder).unwrap();
    let request = std::thread::scope(|scope| {
        let served = scope.spawn(|| {
            let (mut stream, _) = listener.accept().unwrap();
            let line = read_bounded_line(&stream, MAX_LINE).unwrap();
            write_json_line(&mut stream, &Reply::Started).unwrap();
            serde_json::from_str::<Request>(&line).unwrap()
        });
        text(&with_displays(&["DP-1"]));
        served.join().unwrap()
    });
    let target = Target::Display { output: "DP-1".into() };
    assert_eq!(
        request,
        Request::Start {
            target,
            pointer: true,
            desktop_sound: true,
            microphone: false,
        }
    );
}

#[test]
fn a_start_that_names_no_single_target_is_refused_before_the_recorder_hears_of_it() {
    let home = TempHome::new("record-invalid");
    for args in [
        vec!["--display", "DP-1", "--window", "0x2a"],
        vec!["--display", "DP-1", "--display", "DP-2"],
        vec!["--display"],
        vec!["--region", "DP-1"],
        vec!["--region", "DP-1:0,0,0x10"],
        vec!["--region", "DP-1:-1,0,10x10"],
        vec!["--region", ":0,0,10x10"],
        vec!["--no-pointer=yes"],
        vec!["DP-1"],
    ] {
        let output = home.run(&[vec!["record", "start"], args.clone()].concat(), None);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
    for act in ["start", "stop", "status"] {
        let help = home.run(&["record", act, "--help"], None);
        assert!(text(&help).starts_with(&format!("Usage: crowbar record {act}")));
    }
}

#[test]
fn a_refusal_that_comes_before_the_request_is_read_is_still_told() {
    let home = TempHome::new("record-turned-away");
    let path = home.root.join("recorder");
    let listener = UnixListener::bind(&path).unwrap();
    let reply = Reply::Refused {
        refusal: Refusal::Thread,
        message: "Only the person can record the screen.".into(),
    };
    let env = [(SOCKET_ENV, path.to_str().unwrap())];
    let outputs: Vec<_> = std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..20 {
                write_json_line(&mut listener.accept().unwrap().0, &reply).unwrap();
            }
        });
        (0..20)
            .map(|_| home.run_with_env(&["record", "status"], None, &env))
            .collect()
    });
    for output in outputs {
        assert_eq!(output.status.code(), Some(5), "{output:?}");
    }
}

#[test]
fn a_start_says_what_is_heard_and_a_discard_what_became_of_the_file() {
    let home = TempHome::new("record-sound");
    let target = Target::Display { output: "DP-1".into() };
    for (flags, desktop_sound, microphone) in [
        (&["--no-sound"][..], false, false),
        (&["--microphone"][..], true, true),
        (&["--no-sound", "--microphone"][..], false, true),
    ] {
        let request = Request::Start {
            target: target.clone(),
            pointer: true,
            desktop_sound,
            microphone,
        };
        let args = [&["record", "start", "--display", "DP-1"][..], flags].concat();
        text(&exchange(&home, &args, &request, &Reply::Started));
    }
    let discard = Request::Discard { id: None };
    let said = text(&exchange(&home, &["record", "discard"], &discard, &Reply::Discarded));
    assert_eq!(said.trim(), "Moved the recording to the Trash.");
}

#[test]
fn a_pause_and_a_resume_answer_with_what_the_recorder_is_doing() {
    let home = TempHome::new("record-pause");
    let path = home.root.join("recorder");
    for (act, request, paused, said) in [
        (
            "pause",
            Request::Pause { id: None },
            true,
            "Paused at 1:23, recording DP-1.\nSound: none.",
        ),
        (
            "resume",
            Request::Resume { id: None },
            false,
            "Recording DP-1 for 1:23.\nSound: none.",
        ),
    ] {
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let status = State::Recording {
            id: 1,
            target: Target::Display { output: "DP-1".into() },
            elapsed_ms: 83_400,
            paused,
            desktop_sound: Source::Off,
            microphone: Source::Off,
            camera: Source::Off,
            thread: None,
        };
        let output = std::thread::scope(|scope| {
            scope.spawn(|| {
                for (expected, reply) in [(&request, Reply::Changed), (&Request::Status, Reply::Status { status })] {
                    let (mut stream, _) = listener.accept().unwrap();
                    let line = read_bounded_line(&stream, MAX_LINE).unwrap();
                    assert_eq!(&serde_json::from_str::<Request>(&line).unwrap(), expected);
                    write_json_line(&mut stream, &reply).unwrap();
                }
            });
            home.run_with_env(&["record", act], None, &[(SOCKET_ENV, path.to_str().unwrap())])
        });
        assert_eq!(text(&output).trim(), said);
    }
}
