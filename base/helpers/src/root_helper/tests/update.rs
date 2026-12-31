use super::super::acts::{ResolvedAct, SoftwareAct};
use super::super::exec::hold_acts;
use super::super::fulcrum::AskOutcome;
use super::super::session::serve_connection;
use super::clean_up::{StandIn, named};
use super::{FakeBackend, NOW, PERSON_UID, exchange_pair, exchange_stream, patience, person_cred};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{
    ActRow, ActWords, AppPackages, AskAct, BatchWords, CleanUpRequest, CleanedUp, MAX_KEPT_PACKAGES, MAX_REPLY_FRAME,
    OutputStream, PROTOCOL_VERSION, RESTORE_WAITS, RestartReason, RootAct, RootErrorCode, RootReply, RootRequest,
    UpdateAnswer, UpdatePart, UpdateRequest, UpdateStep, UpdateStepState, update_snapshot_label,
};
use serde_json::{Value, json};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;

const LABEL: &str = "update-20261225-150500";

fn person() -> FakeBackend {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    backend
}

fn everything(apps: &[&str]) -> UpdateRequest {
    UpdateRequest {
        snapshot: true,
        system: true,
        apps: apps
            .iter()
            .map(|name| AppPackages {
                name: name.to_string(),
                packages: vec![format!("lib{name}")],
            })
            .collect(),
        clean_up: None,
    }
}

fn frames_of(
    backend: &FakeBackend,
    request: &UpdateRequest,
    let_go: Option<(usize, Sender<()>)>,
) -> Result<Vec<RootReply>, FrameError> {
    let request = RootRequest::Act {
        act: RootAct::software_update_everything(request),
        thread_id: None,
    };
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        client.handshake_before(PROTOCOL_VERSION, deadline)?;
        client.write_frame_before(&request, deadline)?;
        let mut frames = Vec::new();
        let mut begun = 0;
        loop {
            let frame = client.read_frame_before::<RootReply>(deadline)?;
            let begins = matches!(
                &frame,
                RootReply::Step {
                    state: UpdateStepState::Begins,
                    ..
                }
            );
            let ends = matches!(&frame, RootReply::Ok { .. } | RootReply::Error { .. });
            frames.push(frame);
            if let (true, Some((goes_at, gate))) = (begins, &let_go) {
                if begun == *goes_at {
                    client.into_inner().shutdown(Shutdown::Both).unwrap();
                    gate.send(()).unwrap();
                    return Ok(frames);
                }
                begun += 1;
                gate.send(()).unwrap();
            }
            if ends {
                return Ok(frames);
            }
        }
    });
    serve_connection(server_stream, person_cred(), PERSON_UID, backend);
    client.join().unwrap()
}

fn frames_with_a_turn(
    backend: &FakeBackend,
    keep: &[&str],
    turn: impl FnOnce(FramedStream) -> Option<FramedStream> + Send,
) -> Vec<RootReply> {
    let request = UpdateRequest {
        clean_up: Some(CleanUpRequest {
            keep: named(keep).into_iter().collect(),
        }),
        ..everything(&[])
    };
    let request = RootRequest::Act {
        act: RootAct::software_update_everything(&request),
        thread_id: None,
    };
    let (client, server) = UnixStream::pair().unwrap();
    std::thread::scope(|scope| {
        let client = scope.spawn(move || {
            let mut client = FramedStream::from_stream(client, MAX_REPLY_FRAME);
            client.handshake_before(PROTOCOL_VERSION, patience()).unwrap();
            client.write_frame_before(&request, patience()).unwrap();
            let (mut frames, mut turn) = (Vec::new(), Some(turn));
            loop {
                let frame: RootReply = client.read_frame_before(patience()).unwrap();
                let ends = matches!(&frame, RootReply::Ok { .. } | RootReply::Error { .. });
                let is_a_turn = matches!(&frame, RootReply::YourTurn { .. });
                frames.push(frame);
                if is_a_turn {
                    let turn = turn.take().expect("one turn");
                    match turn(client) {
                        Some(back) => client = back,
                        None => return frames,
                    }
                }
                if ends {
                    return frames;
                }
            }
        });
        serve_connection(server, person_cred(), PERSON_UID, backend);
        client.join().unwrap()
    })
}

fn goes_on(mut client: FramedStream, keep: &[&str]) -> FramedStream {
    client
        .write_frame_before(&json!({ "op": "go_on", "keep": keep }), patience())
        .unwrap();
    client
}

fn aged() -> StandIn {
    let system = StandIn::new();
    for version in ["6.18.60_1", "6.18.61_1", "6.18.69_1"] {
        system.kernel(version);
    }
    for name in ["libone", "libtwo", "nss"] {
        system.unneeded(name, &[&format!("/usr/lib/{name}.so")]);
    }
    system.write("var/cache/xbps/mesa-2_1.x86_64.xbps", "1234");
    system
}

fn answer(frames: &[RootReply]) -> UpdateAnswer {
    match frames.last() {
        Some(RootReply::Ok { result }) => serde_json::from_value(result.clone()).unwrap(),
        other => panic!("the update did not end with an answer: {other:?}"),
    }
}

fn install(package: &str) -> ResolvedAct {
    ResolvedAct::Software(SoftwareAct::install(vec![package.into()], false))
}

fn system() -> ResolvedAct {
    ResolvedAct::Software(SoftwareAct::Update { xbps_on_hold: false })
}

fn step(step: UpdateStep, state: UpdateStepState, app: Option<&str>, message: Option<&str>) -> RootReply {
    RootReply::Step {
        step,
        state,
        app: app.map(str::to_string),
        label: None,
        message: message.map(str::to_string),
    }
}

#[test]
fn an_update_is_one_ask_and_tells_each_part_as_it_goes() {
    let mut backend = person();
    backend.restart = vec![RestartReason::Kernel];
    backend.update_snapshots = Ok([1, 2, 3].map(|day| update_snapshot_label(day * 86_400)).to_vec());
    let frames = frames_of(&backend, &everything(&["spotify"]), None).unwrap();

    let command = |label: &str, command: &str| ActRow::machine(label, command);
    assert_eq!(
        *backend.asked_acts.lock().unwrap(),
        [AskAct::Batch(BatchWords {
            require_person: false,
            title: "Update everything".into(),
            acts: vec![
                ActWords {
                    title: "Take a snapshot".into(),
                    sentence: Some(
                        "A read-only snapshot of the system files. Your home is not in it. If it cannot be made, nothing is updated."
                            .into()
                    ),
                    rows: vec![
                        ActRow::machine("Label", LABEL),
                        ActRow::machine("Then removes", "update-19700102-000000"),
                    ],
                },
                ActWords {
                    title: "Update all software".into(),
                    sentence: None,
                    rows: vec![
                        command("Command", "/usr/bin/xbps-install -Suy xbps"),
                        command("Then", "/usr/bin/xbps-install -Suy"),
                    ],
                },
                ActWords {
                    title: "Install software".into(),
                    sentence: None,
                    rows: vec![
                        ActRow::machine("For", "spotify"),
                        ActRow::machine("Packages", "libspotify"),
                        command("Command", "/usr/bin/xbps-install -y -- libspotify"),
                        command("Then", "/usr/bin/xbps-pkgdb -m manual -- libspotify"),
                    ],
                },
            ],
        })]
    );
    let output = |text: &str| RootReply::Output {
        stream: OutputStream::Stdout,
        text: text.into(),
    };
    assert_eq!(
        frames[..frames.len() - 1],
        [
            RootReply::Running,
            step(UpdateStep::Snapshot, UpdateStepState::Begins, None, None),
            RootReply::Step {
                step: UpdateStep::Snapshot,
                state: UpdateStepState::Done,
                app: None,
                label: Some(LABEL.into()),
                message: None,
            },
            step(UpdateStep::System, UpdateStepState::Begins, None, None),
            output("running act:software.update\n"),
            step(UpdateStep::System, UpdateStepState::Done, None, None),
            step(UpdateStep::App, UpdateStepState::Begins, Some("spotify"), None),
            output("running act:software.install\n"),
            step(UpdateStep::App, UpdateStepState::Done, Some("spotify"), None),
        ]
    );
    let answer = answer(&frames);
    assert_eq!(answer.snapshot.as_deref(), Some(LABEL));
    assert_eq!(answer.removed_snapshots, ["update-19700102-000000"]);
    assert_eq!(
        answer.system,
        Some(UpdatePart {
            ok: true,
            message: None
        })
    );
    assert!(answer.apps[0].ok);
    assert_eq!(answer.restart, [RestartReason::Kernel]);
    assert_eq!(backend.executed(), [system(), install("libspotify")]);
    let event = &backend.events()[0];
    assert_eq!(
        (event.op.as_str(), event.outcome.as_str()),
        ("act:software.update-everything", "ok")
    );
}

#[test]
fn a_snapshot_that_cannot_be_made_changes_nothing() {
    let mut backend = person();
    backend.snapshot_fails = Some((RootErrorCode::IoError, "No space left on device".into()));
    let frames = frames_of(&backend, &everything(&["spotify"]), None).unwrap();
    assert!(backend.executed().is_empty());
    assert_eq!(
        frames,
        [
            RootReply::Running,
            step(UpdateStep::Snapshot, UpdateStepState::Begins, None, None),
            step(
                UpdateStep::Snapshot,
                UpdateStepState::Failed,
                None,
                Some("No space left on device")
            ),
            RootReply::Error {
                code: RootErrorCode::IoError,
                message: "No space left on device".into(),
            },
        ]
    );
    assert_eq!(backend.events()[0].outcome, "error:no_snapshot:io-error");
}

#[test]
fn a_store_that_takes_no_snapshot_refuses_the_update_before_any_ask() {
    let mut backend = person();
    backend.update_snapshots = Err((RootErrorCode::Conflict, "Snapshot limit reached".into()));
    let frames = frames_of(&backend, &everything(&[]), None).unwrap();
    assert!(
        matches!(
            &frames[..],
            [RootReply::Error {
                code: RootErrorCode::Conflict,
                ..
            }]
        ),
        "{frames:?}"
    );
    assert!(backend.asked_as().is_empty());

    let without = UpdateRequest {
        snapshot: false,
        ..everything(&[])
    };
    let frames = frames_of(&backend, &without, None).unwrap();
    assert_eq!(answer(&frames).snapshot, None);
    assert!(backend.made_for_updates.lock().unwrap().is_empty());
    let AskAct::Batch(asked) = &backend.asked_acts.lock().unwrap()[0] else {
        panic!("an update is asked for as its parts");
    };
    assert_eq!(asked.title, "Update everything");
    assert_eq!(asked.acts.len(), 1);
    assert_eq!(
        asked.acts[0].sentence.as_deref(),
        Some("No snapshot is taken first, so you cannot go back.")
    );
}

#[test]
fn an_update_of_no_system_package_is_asked_for_as_what_it_installs() {
    for (snapshot, acts) in [(false, 1), (true, 2)] {
        let backend = person();
        let request = UpdateRequest {
            snapshot,
            system: false,
            ..everything(&["spotify"])
        };
        let frames = frames_of(&backend, &request, None).unwrap();
        assert_eq!(answer(&frames).system, None);
        let loads_the_lists_first = ResolvedAct::Software(SoftwareAct::install(vec!["libspotify".into()], true));
        assert_eq!(backend.executed(), [loads_the_lists_first]);
        let AskAct::Batch(asked) = &backend.asked_acts.lock().unwrap()[0] else {
            panic!("an update is asked for as its parts");
        };
        assert_eq!(asked.title, "Install packages for apps");
        assert_eq!(asked.acts.len(), acts);
        assert_eq!(asked.acts.last().unwrap().title, "Install software");
    }
}

#[test]
fn what_is_installed_is_read_once_for_a_request_whatever_it_installs() {
    let backend = person();
    frames_of(&backend, &everything(&["one", "two", "three"]), None).unwrap();
    assert_eq!(backend.installed_reads.load(Ordering::Relaxed), 1);

    let backend = person();
    let install = |package: &str| RootAct::software_install(&[package.to_string()], None);
    let batch = RootRequest::Batch {
        acts: ["one", "two", "three"].map(install).to_vec(),
        thread_id: None,
    };
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, batch).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert_eq!(backend.executed().len(), 3);
    assert_eq!(backend.installed_reads.load(Ordering::Relaxed), 1);
}

#[test]
fn a_part_that_fails_is_named_and_the_next_still_runs() {
    for (fails, system_ok, apps_ok, outcome) in [
        (0, false, [true, true], "ok:system_failed"),
        (1, true, [false, true], "ok:apps_failed=1"),
    ] {
        let mut backend = person();
        backend.fail_on_act = Some(fails);
        let frames = frames_of(&backend, &everything(&["spotify", "zoom"]), None).unwrap();
        let answer = answer(&frames);
        assert_eq!(answer.system.unwrap().ok, system_ok);
        assert_eq!(answer.apps.iter().map(|app| app.ok).collect::<Vec<_>>(), apps_ok);
        assert_eq!(
            answer.apps.iter().find(|app| !app.ok).map(|app| app.message.clone()),
            (!apps_ok[0]).then(|| Some("simulated failure".into()))
        );
        assert_eq!(backend.executed().len(), 3);
        assert_eq!(backend.events()[0].outcome, outcome);
    }
}

#[test]
fn a_caller_that_goes_during_a_part_lets_it_finish_and_no_later_one_begins() {
    let every_act = [system(), install("libspotify"), install("libzoom")];
    for goes_at in 0..=every_act.len() {
        let (gate, holds) = std::sync::mpsc::channel();
        let mut backend = person();
        backend.holds = Some(Mutex::new(holds));
        let frames = frames_of(&backend, &everything(&["spotify", "zoom"]), Some((goes_at, gate))).unwrap();
        assert!(matches!(frames.last(), Some(RootReply::Step { .. })));
        assert_eq!(backend.made_for_updates.lock().unwrap().len(), 1);
        assert_eq!(backend.executed(), every_act[..goes_at]);
        let outcome = backend.events()[0].outcome.clone();
        assert_eq!(
            outcome,
            match goes_at {
                0 => "cancelled:update_stopped_before_system",
                3 => "ok",
                _ => "cancelled:update_stopped_before_apps",
            }
        );
    }
}

#[test]
fn a_caller_gone_before_the_snapshot_begins_leaves_none_made_and_none_removed() {
    let mut backend = person();
    backend.answers_once_gone = true;
    backend.update_snapshots = Ok([1, 2, 3].map(|day| update_snapshot_label(day * 86_400)).to_vec());
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        client.handshake_before(PROTOCOL_VERSION, patience()).unwrap();
        let request = RootRequest::Act {
            act: RootAct::software_update_everything(&everything(&["spotify"])),
            thread_id: None,
        };
        client.write_frame_before(&request, patience()).unwrap();
    });
    serve_connection(server_stream, person_cred(), PERSON_UID, &backend);
    client.join().unwrap();
    assert_eq!(backend.asked_as().len(), 1);
    assert!(backend.made_for_updates.lock().unwrap().is_empty());
    assert!(backend.executed().is_empty());
    assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected_before_run");
}

#[test]
fn an_update_cleans_up_once_the_apps_are_in_place_and_removes_no_more_than_it_asked_for() {
    let mut backend = person();
    backend.restart = vec![RestartReason::Kernel];
    backend.system = Some(aged());
    let system = backend.system.as_ref().unwrap();
    let frames = frames_with_a_turn(&backend, &["nss"], |client| {
        assert_eq!(system.ran(), [""; 0], "nothing goes before the caller's turn is over");
        system.unneeded("libnew", &["/usr/lib/libnew.so"]);
        system.kernel("6.18.62_1");
        let another = person();
        let install = super::install_request("tree", None);
        let reply = exchange_pair(person_cred(), PERSON_UID, &another, install).unwrap();
        assert_eq!(reply, RootReply::Running, "another act may run in the caller's turn");
        Some(goes_on(client, &["libtwo", "no-such-package"]))
    });
    let AskAct::Batch(asked) = &backend.asked_acts.lock().unwrap()[0] else {
        panic!("an update is asked for as its parts");
    };
    assert_eq!(
        asked.acts.last().unwrap(),
        &ActWords {
            title: "Clean up".into(),
            sentence: Some("Runs only when the software above was updated.".into()),
            rows: vec![
                ActRow::machine("Old kernels", "6.18.60_1 6.18.61_1"),
                ActRow::machine("Unused packages", "libone libtwo"),
                ActRow::words("Downloads", "Every package file in /var/cache/xbps"),
            ],
        }
    );
    let after_the_system = frames
        .iter()
        .skip_while(|frame| **frame != step(UpdateStep::System, UpdateStepState::Done, None, None))
        .filter(|frame| !matches!(frame, RootReply::Output { .. }));
    assert_eq!(
        after_the_system.take(4).cloned().collect::<Vec<_>>(),
        [
            step(UpdateStep::System, UpdateStepState::Done, None, None),
            RootReply::YourTurn {
                restart: vec![RestartReason::Kernel],
                packages: vec!["libone".into(), "libtwo".into()],
            },
            step(UpdateStep::CleanUp, UpdateStepState::Begins, None, None),
            step(UpdateStep::CleanUp, UpdateStepState::Done, None, None),
        ]
    );
    let cleaned = answer(&frames).clean_up.unwrap();
    assert_eq!(cleaned.kernels, ["6.18.60_1", "6.18.61_1"]);
    assert_eq!(cleaned.packages, ["libone"]);
    assert_eq!(cleaned.downloads, 1);
    assert!(cleaned.problems.is_empty());
    assert_eq!(system.installed(), named(&["libnew", "libtwo", "nss"]));
    assert!(system.at("boot/vmlinuz-6.18.62_1").exists());
    assert_eq!(backend.events()[0].outcome, "ok");
}

type Turn = fn(FramedStream) -> Option<FramedStream>;

#[test]
fn nothing_is_cleaned_up_unless_the_caller_goes_on() {
    let garbled: [(&str, &str, Turn); 5] = [
        ("it goes", "did not say", |_| None),
        ("it asks for something else", "did not say", |mut client| {
            client
                .write_frame_before(&json!({ "op": "go_on", "keep": [], "remove": ["nss"] }), patience())
                .unwrap();
            Some(client)
        }),
        ("it names what is no package", "Invalid XBPS package name", |client| {
            Some(goes_on(client, &["-R"]))
        }),
        ("it names too many", "at most 512", |client| {
            let many: Vec<String> = (0..=MAX_KEPT_PACKAGES).map(|n| format!("p{n}")).collect();
            Some(goes_on(client, &many.iter().map(String::as_str).collect::<Vec<_>>()))
        }),
        ("it goes once it said so", "", |client| {
            let running = hold_acts();
            goes_on(client, &[]).into_inner().shutdown(Shutdown::Both).unwrap();
            drop(running);
            None
        }),
    ];
    for (why, said, turn) in garbled {
        let mut backend = person();
        backend.system = Some(aged());
        let frames = frames_with_a_turn(&backend, &[], turn);
        if let Some(RootReply::Ok { .. }) = frames.last() {
            let cleaned = answer(&frames).clean_up.unwrap();
            assert_eq!(cleaned, CleanedUp::none(cleaned.problems[0].clone()), "{why}");
            assert!(cleaned.problems[0].contains(said), "{why}: {cleaned:?}");
        }
        let system = backend.system.as_ref().unwrap();
        assert_eq!(system.ran(), [""; 0], "{why}");
        assert!(system.at("var/cache/xbps/mesa-2_1.x86_64.xbps").exists(), "{why}");
        assert_eq!(backend.events()[0].outcome, "ok:clean_up_problems=1", "{why}");
    }
}

#[test]
fn a_restore_that_comes_while_the_question_waits_leaves_every_part_undone() {
    for snapshot in [true, false] {
        let mut backend = person();
        backend.restore_comes_at_the_ask = true;
        let request = UpdateRequest {
            snapshot,
            ..everything(&["spotify"])
        };
        let refused = RootReply::Error {
            code: RootErrorCode::Conflict,
            message: RESTORE_WAITS.into(),
        };
        assert_eq!(frames_of(&backend, &request, None).unwrap(), [refused]);
        assert_eq!((backend.asked_as().len(), backend.executed().len()), (1, 0));
        assert!(backend.made_for_updates.lock().unwrap().is_empty());
    }
}

#[test]
fn a_restore_that_comes_during_an_update_leaves_the_parts_after_it_undone() {
    let mut backend = person();
    backend.restore_comes_with_act = Some(0);
    let answer = answer(&frames_of(&backend, &everything(&["spotify"]), None).unwrap());
    assert!(answer.system.unwrap().ok);
    assert_eq!(answer.apps[0].message.as_deref(), Some(RESTORE_WAITS));
    assert_eq!(backend.executed(), [system()]);
}

#[test]
fn nothing_is_cleaned_up_once_the_system_is_to_go_back_to_a_snapshot() {
    let mut backend = person();
    backend.system = Some(aged());
    let backend = &backend;
    let frames = frames_with_a_turn(backend, &[], |client| {
        backend.restore_waits.store(true, Ordering::Relaxed);
        Some(goes_on(client, &[]))
    });
    let answer = answer(&frames);
    assert!(answer.system.unwrap().ok);
    assert_eq!(answer.clean_up, Some(CleanedUp::none(RESTORE_WAITS.into())));
    assert_eq!(backend.system.as_ref().unwrap().ran(), [""; 0]);
}

#[test]
fn an_update_whose_system_part_failed_cleans_up_nothing_and_gives_no_turn() {
    let mut backend = person();
    backend.system = Some(aged());
    backend.fail_on_act = Some(0);
    let frames = frames_with_a_turn(&backend, &[], |_| panic!("no turn"));
    assert_eq!(answer(&frames).clean_up, None);
    assert_eq!(backend.system.as_ref().unwrap().ran(), [""; 0]);
}

#[test]
fn a_clean_up_that_removes_nothing_says_why() {
    let mut backend = person();
    let system = StandIn::new();
    std::fs::remove_file(system.at("proc/sys/kernel/osrelease")).unwrap();
    backend.system = Some(system);
    let frames = frames_with_a_turn(&backend, &[], |client| Some(goes_on(client, &[])));
    let cleaned = answer(&frames).clean_up.unwrap();
    let [why] = cleaned.problems.as_slice() else {
        panic!("one reason: {:?}", cleaned.problems);
    };
    assert!(why.contains("Which kernels are old could not be told"), "{why}");
    assert_eq!(
        cleaned,
        CleanedUp {
            problems: vec![why.clone()],
            ..CleanedUp::default()
        }
    );
    assert!(frames.contains(&step(UpdateStep::CleanUp, UpdateStepState::Failed, None, Some(why))));
    assert_eq!(backend.events()[0].outcome, "ok:clean_up_problems=1");
}

#[test]
fn a_repeated_moment_takes_the_next_free_second() {
    let mut backend = person();
    backend.update_snapshots = Ok(vec![update_snapshot_label(NOW), update_snapshot_label(NOW + 1)]);
    let frames = frames_of(&backend, &everything(&[]), None).unwrap();
    assert_eq!(answer(&frames).snapshot.as_deref(), Some("update-20261225-150502"));

    backend.update_snapshots = Ok((0..60).map(|second| update_snapshot_label(NOW + second)).collect());
    let frames = frames_of(&backend, &everything(&[]), None).unwrap();
    assert!(
        matches!(
            &frames[..],
            [RootReply::Error {
                code: RootErrorCode::Conflict,
                ..
            }]
        ),
        "{frames:?}"
    );
}

fn refused(request: RootRequest) -> (RootErrorCode, String) {
    let backend = person();
    let reply = exchange_pair(person_cred(), PERSON_UID, &backend, request).unwrap();
    assert!(backend.asked_as().is_empty());
    assert!(backend.executed().is_empty());
    match reply {
        RootReply::Error { code, message } => (code, message),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn what_an_update_may_not_ask_for_is_refused_before_any_ask() {
    let act = |args: Value| RootAct::Action {
        thing: "software".into(),
        act: "update-everything".into(),
        args,
    };
    for args in [
        json!({}),
        json!({"snapshot": true, "system": false, "apps": []}),
        json!({"snapshot": true, "system": true, "apps": [], "command": ["/usr/bin/true"]}),
        json!({"snapshot": true, "system": true, "apps": [{"name": "x", "packages": ["nss"], "argv": ["true"]}]}),
        json!({"snapshot": true, "system": true, "apps": [{"name": "x", "packages": ["--yes"]}]}),
        json!({"snapshot": true, "system": true, "apps": [{"name": "Sign in again", "packages": ["nss"]}]}),
        json!({"snapshot": true, "system": true, "apps": [], "clean_up": {"keep": [], "remove": ["nss"]}}),
        json!({"snapshot": true, "system": true, "apps": [], "clean_up": {"keep": ["--yes"]}}),
        json!({"snapshot": true, "system": false, "apps": [{"name": "x", "packages": ["nss"]}], "clean_up": {"keep": []}}),
    ] {
        let (code, message) = refused(RootRequest::Act {
            act: act(args.clone()),
            thread_id: None,
        });
        assert_eq!(code, RootErrorCode::InvalidInput, "{args}: {message}");
    }
    let (code, message) = refused(RootRequest::Batch {
        acts: vec![RootAct::software_update_everything(&everything(&[]))],
        thread_id: None,
    });
    assert_eq!(code, RootErrorCode::InvalidInput);
    assert_eq!(
        message,
        "Ask for 'software update-everything' by itself. It cannot be one act of a list."
    );
    let (code, message) = refused(RootRequest::Act {
        act: RootAct::snapshots_create(LABEL),
        thread_id: None,
    });
    assert_eq!(code, RootErrorCode::InvalidInput);
    assert!(message.contains("kept for updates"), "{message}");
}
