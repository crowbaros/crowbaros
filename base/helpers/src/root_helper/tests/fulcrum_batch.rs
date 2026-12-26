use super::super::acts::{PowerAct, ResolvedAct, ServiceAct, SnapshotAct, SoftwareAct};
use super::super::fulcrum::AskOutcome;
use super::super::plan::ResolvedPlan;
use super::super::session::serve_connection;
use super::{
    FakeBackend, PERSON_UID, TempSocket, answer_yes_as_fulcrum, exchange_pair, exchange_stream, install_request,
    patience, person_cred, service_request, spawn_mock_fulcrum, thread_cred, wait_until,
};
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::peer::PeerCred;
use crowbar_ipc::root_helper::{
    ActRow, ActWords, AskAct, CallerIdentity, FULCRUM_ASK_VERSION, FulcrumAskDecision, FulcrumAskReply,
    FulcrumAskRequest, MAX_BATCH_ACTS, MAX_PACKAGES_PER_ACT, MAX_REPLY_FRAME, OutputStream, PROTOCOL_VERSION, RootAct,
    RootErrorCode, RootReply, RootRequest,
};
use serde_json::{Value, json};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[test]
fn exact_fulcrum_yes_runs_software_install_and_streams_output() {
    let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask {
            id,
            caller,
            thread,
            act,
            ..
        } = req
        else {
            panic!("expected ask request, got {req:?}");
        };
        assert_eq!(caller, "person");
        assert_eq!(thread, None);
        assert_eq!(
            act,
            AskAct::One(ActWords {
                title: "Install software".into(),
                sentence: None,
                rows: vec![
                    ActRow::machine("Packages", "ripgrep"),
                    ActRow::machine("Command", "/usr/bin/xbps-install -y -- ripgrep"),
                    ActRow::machine("Then", "/usr/bin/xbps-pkgdb -m manual -- ripgrep"),
                ],
            })
        );
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act,
            })
            .unwrap();
    });

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    let cred = PeerCred {
        pid: 9001,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let req = RootRequest::Act {
        act: RootAct::Action {
            thing: "software".into(),
            act: "install".into(),
            args: json!({ "packages": ["ripgrep"] }),
        },
        thread_id: None,
    };

    let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
    fulcrum.join().unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert_eq!(
        outputs,
        vec![(OutputStream::Stdout, "running act:software.install\n".to_string())]
    );
    assert_eq!(
        backend.executed(),
        vec![ResolvedAct::Software(SoftwareAct::install(
            vec!["ripgrep".into()],
            false
        ))]
    );
}

#[test]
fn fulcrum_no_lost_connection_and_mismatched_act_each_run_nothing() {
    let cred = PeerCred {
        pid: 9002,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let req = RootRequest::Act {
        act: RootAct::Action {
            thing: "software".into(),
            act: "remove".into(),
            args: json!({ "packages": ["tree"] }),
        },
        thread_id: None,
    };

    let (sock_no, fulcrum_no) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { id, act, .. } = req else {
            panic!("expected ask");
        };
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::No,
                reason: Some("refused".into()),
                act,
            })
            .unwrap();
    });
    let mut backend_no = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend_no.fulcrum_socket = Some(sock_no.0.clone());
    let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_no, req.clone()).unwrap();
    fulcrum_no.join().unwrap();
    assert!(outputs.is_empty());
    assert!(matches!(
        reply,
        RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            ..
        }
    ));
    assert!(backend_no.executed().is_empty(), "a no must run nothing");

    let (sock_drop, fulcrum_drop) = spawn_mock_fulcrum(|framed, _req| {
        drop(framed);
    });
    let mut backend_drop = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend_drop.fulcrum_socket = Some(sock_drop.0.clone());
    let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_drop, req.clone()).unwrap();
    fulcrum_drop.join().unwrap();
    assert!(outputs.is_empty());
    assert!(matches!(reply, RootReply::Password { .. }), "{reply:?}");
    assert!(
        backend_drop.executed().is_empty(),
        "a lost Fulcrum connection must run nothing"
    );

    let (sock_mismatch, fulcrum_mismatch) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { id, .. } = req else {
            panic!("expected ask");
        };
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act: AskAct::One(ActWords {
                    title: "Remove software".into(),
                    sentence: None,
                    rows: vec![ActRow::machine("Packages", "something-else")],
                }),
            })
            .unwrap();
    });
    let mut backend_mismatch = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend_mismatch.fulcrum_socket = Some(sock_mismatch.0.clone());
    let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_mismatch, req.clone()).unwrap();
    fulcrum_mismatch.join().unwrap();
    assert!(outputs.is_empty());
    assert!(matches!(
        reply,
        RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            ..
        }
    ));
    assert!(
        backend_mismatch.executed().is_empty(),
        "a mismatched act must run nothing"
    );

    let (sock_id, fulcrum_id) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { act, .. } = req else {
            panic!("expected ask");
        };
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id: "wrong-id".into(),
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act,
            })
            .unwrap();
    });
    let mut backend_id = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend_id.fulcrum_socket = Some(sock_id.0.clone());
    let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_id, req).unwrap();
    fulcrum_id.join().unwrap();
    assert!(outputs.is_empty());
    assert!(matches!(
        reply,
        RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            ..
        }
    ));
    assert!(backend_id.executed().is_empty(), "a mismatched id must run nothing");
}

#[test]
fn caller_disconnect_cancels_waiting_ask_on_fulcrum_and_runs_nothing() {
    let (asked_tx, asked_rx) = std::sync::mpsc::channel();
    let (cancelled_tx, cancelled_rx) = std::sync::mpsc::channel();
    let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
        let FulcrumAskRequest::Ask { id, .. } = req else {
            panic!("expected ask");
        };
        asked_tx.send(()).unwrap();
        let next: FulcrumAskRequest = framed.read_frame_before(patience()).unwrap();
        assert_eq!(next, FulcrumAskRequest::Cancel { id });
        cancelled_tx.send(()).unwrap();
    });

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    let cred = PeerCred {
        pid: 9003,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
        framed
            .write_frame_before(
                &RootRequest::Act {
                    act: RootAct::Action {
                        thing: "software".into(),
                        act: "install".into(),
                        args: json!({ "packages": ["jq"] }),
                    },
                    thread_id: None,
                },
                deadline,
            )
            .unwrap();
        asked_rx.recv_timeout(Duration::from_secs(20)).unwrap();
        drop(framed);
    });
    serve_connection(server_stream, cred, PERSON_UID, &backend);
    client.join().unwrap();
    cancelled_rx.recv_timeout(Duration::from_secs(20)).unwrap();
    fulcrum.join().unwrap();
    assert!(backend.executed().is_empty());
    assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected");
}

#[test]
fn batch_runs_in_order_behind_one_ask_and_stops_on_first_failure() {
    let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { id, act, .. } = req else {
            panic!("expected ask");
        };
        assert_eq!(titles(&act), ["2 acts as root", "Install software", "Remove software"]);
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act,
            })
            .unwrap();
    });

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    backend.fail_on_act = Some(0);
    let cred = PeerCred {
        pid: 9004,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let req = RootRequest::Batch {
        acts: vec![
            RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["ripgrep"] }),
            },
            RootAct::Action {
                thing: "software".into(),
                act: "remove".into(),
                args: json!({ "packages": ["tree"] }),
            },
        ],
        thread_id: None,
    };
    let (_outputs, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
    fulcrum.join().unwrap();
    match reply {
        RootReply::Error { code, message } => {
            assert_eq!(code, RootErrorCode::IoError);
            assert!(message.contains("Batch failed at act 1 of 2"), "{message}");
        }
        other => panic!("expected batch failure error, got {other:?}"),
    }
    assert_eq!(backend.executed().len(), 1, "batch must stop at first failure");
}

#[test]
fn no_other_callers_act_runs_between_two_acts_of_a_confirmed_batch() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    backend.act_takes = Duration::from_millis(120);
    let backend = &backend;
    let cred = |pid| PeerCred {
        pid,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let software = |act: &str, args: Value| RootAct::Action {
        thing: "software".into(),
        act: act.into(),
        args,
    };
    let batch = RootRequest::Batch {
        acts: vec![
            software("install", json!({ "packages": ["ripgrep"], "sync": false })),
            software("remove", json!({ "packages": ["tree"] })),
        ],
        thread_id: None,
    };
    let single = RootRequest::Act {
        act: software("update", json!({})),
        thread_id: None,
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(move || exchange_stream(cred(9101), PERSON_UID, backend, batch).unwrap());
        while backend.executed().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let second = scope.spawn(move || exchange_stream(cred(9102), PERSON_UID, backend, single).unwrap());
        assert!(matches!(first.join().unwrap().1, RootReply::Ok { .. }));
        assert!(matches!(second.join().unwrap().1, RootReply::Ok { .. }));
    });
    let order: Vec<&str> = backend.executed().iter().map(ResolvedAct::audit_label).collect();
    assert_eq!(
        order,
        ["act:software.install", "act:software.remove", "act:software.update"],
        "another caller's act ran inside a batch the person said yes to as one"
    );
}

#[test]
fn a_confirmed_act_whose_caller_goes_while_it_waits_for_another_never_runs() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.ask_outcome = AskOutcome::Approved;
    let (release, held) = std::sync::mpsc::channel();
    backend.holds = Some(Mutex::new(held));
    let backend = &backend;
    let cred = |pid| PeerCred {
        pid,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    std::thread::scope(|scope| {
        let first = scope
            .spawn(move || exchange_stream(cred(9201), PERSON_UID, backend, install_request("ripgrep", None)).unwrap());
        while backend.executed().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let leaves = client_stream.try_clone().unwrap();
        let client = scope.spawn(move || {
            let deadline = patience();
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&install_request("jq", None), deadline)
                .unwrap();
            wait_until(|| backend.asked_as().len() == 2);
            leaves.shutdown(std::net::Shutdown::Both).unwrap();
            release.send(()).unwrap();
        });
        serve_connection(server_stream, cred(9202), PERSON_UID, backend);
        client.join().unwrap();
        assert!(matches!(first.join().unwrap().1, RootReply::Ok { .. }));
    });
    assert_eq!(backend.executed().len(), 1, "the withdrawn act ran");
    assert!(
        backend
            .events()
            .iter()
            .any(|e| e.outcome == "cancelled:caller_disconnected_before_run")
    );
}

#[test]
fn invalid_package_names_are_rejected_before_asking_fulcrum() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let cred = PeerCred {
        pid: 9005,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    for bad in ["-y", "--repository", "../evil", "a b", ""] {
        let req = RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": [bad] }),
            },
            thread_id: None,
        };
        let reply = exchange_pair(cred, PERSON_UID, &backend, req).unwrap();
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::InvalidInput,
                    ..
                }
            ),
            "expected InvalidInput for {bad:?}, got {reply:?}"
        );
    }
    assert!(backend.executed().is_empty());
}

#[test]
fn a_threads_act_reaches_fulcrum_as_that_threads_and_runs_on_yes() {
    let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask {
            id,
            caller,
            thread,
            act,
        } = req
        else {
            panic!("expected ask, got {req:?}");
        };
        assert_eq!(caller, "thread");
        assert_eq!(thread.as_deref(), Some("t-0123456789ab"));
        assert!(act.text().contains("Packages: ripgrep"), "{act:?}");
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act,
            })
            .unwrap();
    });
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    let (_, reply) = exchange_stream(
        thread_cred(),
        PERSON_UID,
        &backend,
        install_request("ripgrep", Some("t-ffffffffffff")),
    )
    .unwrap();
    fulcrum.join().unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert_eq!(backend.executed().len(), 1);
    let thread = CallerIdentity::Thread {
        thread_id: "t-0123456789ab".into(),
    };
    assert_eq!(backend.asked_as(), vec![thread.clone()]);
    assert_eq!(backend.events()[0].caller, Some(thread));

    let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { id, thread, act, .. } = req else {
            panic!("expected ask");
        };
        assert_eq!(thread.as_deref(), Some("t-aaaaaaaaaaaa"));
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::No,
                reason: Some("refused".into()),
                act,
            })
            .unwrap();
    });
    let mut lever = FakeBackend::new("0::/crowbar-lever/lever\n");
    lever.fulcrum_socket = Some(sock.0.clone());
    let (_, reply) = exchange_stream(
        thread_cred(),
        PERSON_UID,
        &lever,
        install_request("jq", Some("t-aaaaaaaaaaaa")),
    )
    .unwrap();
    fulcrum.join().unwrap();
    assert!(
        matches!(&reply, RootReply::Error { code: RootErrorCode::PermissionDenied, message } if message.contains("Refused")),
        "{reply:?}"
    );
    assert!(lever.executed().is_empty());
    assert_eq!(lever.events()[0].outcome, "refused:person_no");
}

/// Every frame a caller is sent for `req`, in order.
fn frames_for(backend: &FakeBackend, req: RootRequest) -> Vec<RootReply> {
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
        framed.write_frame_before(&req, deadline).unwrap();
        let mut frames = Vec::new();
        while let Ok(frame) = framed.read_frame_before::<RootReply>(deadline) {
            frames.push(frame);
        }
        frames
    });
    serve_connection(server_stream, thread_cred(), PERSON_UID, backend);
    client.join().unwrap()
}

#[test]
fn a_yes_says_the_act_runs_before_any_output_and_a_no_never_does() {
    let mut yes = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    yes.ask_outcome = AskOutcome::Approved;
    let frames = frames_for(&yes, install_request("ripgrep", None));
    assert_eq!(frames.first(), Some(&RootReply::Running), "{frames:?}");
    assert!(matches!(frames.get(1), Some(RootReply::Output { .. })), "{frames:?}");
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(frames.iter().filter(|f| **f == RootReply::Running).count(), 1);

    let no = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    let frames = frames_for(&no, install_request("ripgrep", None));
    assert!(!frames.contains(&RootReply::Running), "{frames:?}");
}

#[test]
fn a_stop_at_fulcrum_is_told_apart_from_the_persons_no() {
    let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { id, act, .. } = req else {
            panic!("expected ask");
        };
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::No,
                reason: Some("stopped".into()),
                act,
            })
            .unwrap();
    });
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, install_request("jq", None)).unwrap();
    fulcrum.join().unwrap();
    assert!(
        matches!(&reply, RootReply::Error { code: RootErrorCode::PermissionDenied, message }
            if message.starts_with("Stopped at Fulcrum's ask")),
        "{reply:?}"
    );
    assert!(backend.executed().is_empty());
    assert_eq!(backend.events()[0].outcome, "refused:stopped");
}

#[test]
fn a_threads_ask_waits_through_fulcrum_restarting_and_is_sent_again() {
    let sock = TempSocket::new("restart");
    let path = sock.0.clone();
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    let backend = &backend;
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let (reply, act) = std::thread::scope(|scope| {
        let fulcrum = scope.spawn(move || {
            wait_until(|| backend.asked_as().len() >= 2);
            let listener = UnixListener::bind(&path).unwrap();
            {
                let (stream, _) = listener.accept().unwrap();
                let deadline = patience();
                let mut framed = FramedStream::from_stream(stream, super::MAX_REQUEST_FRAME);
                let _hello = framed.read_frame_bytes_before(deadline).unwrap();
                framed
                    .write_frame_before(&json!({ "version": FULCRUM_ASK_VERSION }), deadline)
                    .unwrap();
                let first: FulcrumAskRequest = framed.read_frame_before(deadline).unwrap();
                assert!(matches!(first, FulcrumAskRequest::Ask { .. }));
            }
            drop(listener);
            let _ = std::fs::remove_file(&path);
            std::thread::sleep(Duration::from_millis(200));
            let listener = UnixListener::bind(&path).unwrap();
            answer_yes_as_fulcrum(&listener, "t-0123456789ab")
        });
        let client = scope.spawn(move || {
            let deadline = patience();
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&install_request("ripgrep", None), deadline)
                .unwrap();
            loop {
                match framed.read_frame_before::<RootReply>(deadline).unwrap() {
                    RootReply::Output { .. } | RootReply::Running => {}
                    terminal => return terminal,
                }
            }
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, backend);
        (client.join().unwrap(), fulcrum.join().unwrap())
    });
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert!(act.text().contains("Packages: ripgrep"), "{act:?}");
    assert_eq!(backend.executed().len(), 1);
    assert!(backend.asked_as().len() >= 3, "asked while away, then twice more");
}

#[test]
fn the_persons_ask_ends_when_fulcrum_is_away_and_a_threads_ends_when_its_caller_goes() {
    let sock = TempSocket::new("away");
    let mut person = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    person.fulcrum_socket = Some(sock.0.clone());
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &person, install_request("jq", None)).unwrap();
    assert!(matches!(&reply, RootReply::Password { wrong: false, .. }), "{reply:?}");
    assert_eq!(person.asked_as(), vec![CallerIdentity::Person]);
    assert!(person.executed().is_empty());
    assert_eq!(person.events()[0].outcome, "cancelled:caller_disconnected_at_password");

    let mut thread = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    thread.fulcrum_socket = Some(sock.0.clone());
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
        framed
            .write_frame_before(&install_request("jq", None), deadline)
            .unwrap();
        std::thread::sleep(Duration::from_millis(600));
        drop(framed);
    });
    let started = Instant::now();
    serve_connection(server_stream, thread_cred(), PERSON_UID, &thread);
    client.join().unwrap();
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert!(thread.executed().is_empty());
    assert_eq!(thread.events()[0].outcome, "cancelled:caller_disconnected");
}

#[test]
fn a_stop_during_a_list_lets_the_act_under_way_finish_and_starts_no_more() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.ask_outcome = AskOutcome::Approved;
    let (release, held) = std::sync::mpsc::channel();
    backend.holds = Some(Mutex::new(held));
    let backend = &backend;
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    std::thread::scope(|scope| {
        let client = scope.spawn(move || {
            let deadline = patience();
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootRequest::Batch {
                        acts: vec![
                            RootAct::Action {
                                thing: "software".into(),
                                act: "install".into(),
                                args: json!({ "packages": ["ripgrep"], "sync": false }),
                            },
                            RootAct::Action {
                                thing: "power".into(),
                                act: "restart".into(),
                                args: json!({}),
                            },
                        ],
                        thread_id: None,
                    },
                    deadline,
                )
                .unwrap();
            while framed.read_frame_before::<RootReply>(deadline).unwrap() != RootReply::Running {}
            wait_until(|| backend.executed().len() == 1);
            framed.into_inner().shutdown(std::net::Shutdown::Both).unwrap();
            release.send(()).unwrap();
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, backend);
        client.join().unwrap();
    });
    assert_eq!(
        backend.executed().len(),
        1,
        "a step after the Stop ran: {:?}",
        backend.executed()
    );
    assert_eq!(backend.events()[0].outcome, "cancelled:batch_stopped_before_2");
}

#[test]
fn a_threads_list_of_a_command_and_an_action_names_the_act_that_failed() {
    let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
        let FulcrumAskRequest::Ask { id, act, thread, .. } = req else {
            panic!("expected ask");
        };
        assert_eq!(thread.as_deref(), Some("t-0123456789ab"));
        assert_eq!(
            titles(&act),
            ["2 acts as root", "Run a command as root", "Install software"]
        );
        let AskAct::Batch(batch) = &act else {
            panic!("a list is asked as a batch: {act:?}");
        };
        assert_eq!(
            batch.acts[0].rows,
            [ActRow::machine("Command", "/usr/bin/true"), ActRow::machine("In", "/")]
        );
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act,
            })
            .unwrap();
    });
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    backend.fail_on_act = Some(1);
    let req = RootRequest::Batch {
        acts: vec![
            RootAct::Command {
                argv: vec!["/usr/bin/true".into()],
                cwd: "/".into(),
            },
            RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["ripgrep"] }),
            },
        ],
        thread_id: None,
    };
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, req).unwrap();
    fulcrum.join().unwrap();
    match reply {
        RootReply::Error { message, .. } => assert!(message.starts_with("Batch failed at act 2 of 2"), "{message}"),
        other => panic!("expected the list to stop, got {other:?}"),
    }
    assert_eq!(backend.executed().len(), 2);
}

/// The person's power and snapshot acts each reach Fulcrum as the exact
/// act, and a yes carries out that act and no other (#567).
#[test]
fn power_and_snapshot_acts_run_only_on_fulcrums_yes_to_their_exact_act() {
    let cred = PeerCred {
        pid: 9010,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let cases = [
        (
            "power",
            "restart",
            json!({}),
            ResolvedAct::Power(PowerAct::Restart),
            "/usr/bin/reboot",
        ),
        (
            "power",
            "off",
            json!({}),
            ResolvedAct::Power(PowerAct::Off),
            "/usr/bin/poweroff",
        ),
        (
            "power",
            "sleep",
            json!({}),
            ResolvedAct::Power(PowerAct::Sleep),
            "/usr/bin/zzz",
        ),
        (
            "snapshots",
            "create",
            json!({ "label": "before-update" }),
            ResolvedAct::Snapshots(SnapshotAct::Create {
                label: "before-update".into(),
            }),
            "Label: before-update",
        ),
        (
            "snapshots",
            "restore",
            json!({ "label": "before-update" }),
            ResolvedAct::Snapshots(SnapshotAct::Restore {
                label: "before-update".into(),
            }),
            "at the next boot",
        ),
    ];
    for (thing, act, args, expected, shown) in cases {
        let req = RootRequest::Act {
            act: RootAct::Action {
                thing: thing.into(),
                act: act.into(),
                args,
            },
            thread_id: None,
        };
        for decision in [FulcrumAskDecision::No, FulcrumAskDecision::Yes] {
            let exact = ResolvedPlan::Single(expected.clone()).ask_act();
            let shown = shown.to_string();
            let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
                let FulcrumAskRequest::Ask { id, caller, act, .. } = req else {
                    panic!("expected ask request, got {req:?}");
                };
                assert_eq!(caller, "person");
                assert_eq!(act, exact);
                assert!(act.text().contains(&shown), "{act:?}");
                framed
                    .write_frame(&FulcrumAskReply::Ask {
                        id,
                        decision,
                        reason: None,
                        act,
                    })
                    .unwrap();
            });
            let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
            backend.fulcrum_socket = Some(sock.0.clone());
            let (_, reply) = exchange_stream(cred, PERSON_UID, &backend, req.clone()).unwrap();
            fulcrum.join().unwrap();
            if decision == FulcrumAskDecision::Yes {
                assert!(matches!(reply, RootReply::Ok { .. }), "{thing} {act}: {reply:?}");
                assert_eq!(backend.executed(), vec![expected.clone()], "{thing} {act}");
            } else {
                assert!(
                    matches!(
                        reply,
                        RootReply::Error {
                            code: RootErrorCode::PermissionDenied,
                            ..
                        }
                    ),
                    "{thing} {act}: {reply:?}"
                );
                assert!(backend.executed().is_empty(), "{thing} {act}: a no must run nothing");
            }
        }
    }
}

#[test]
fn bad_power_and_snapshot_arguments_are_rejected_before_asking_fulcrum() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let cred = PeerCred {
        pid: 9011,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let bad = [
        ("power", "restart", json!({ "now": true })),
        ("power", "off", json!(["now"])),
        ("snapshots", "create", json!({})),
        ("snapshots", "create", json!({ "label": "../home" })),
        ("snapshots", "create", json!({ "label": "-r" })),
        ("snapshots", "restore", json!({ "label": "ok", "force": true })),
        ("snapshots", "restore", json!({ "label": 7 })),
    ];
    for (thing, act, args) in bad {
        let req = RootRequest::Act {
            act: RootAct::Action {
                thing: thing.into(),
                act: act.into(),
                args: args.clone(),
            },
            thread_id: None,
        };
        let reply = exchange_pair(cred, PERSON_UID, &backend, req).unwrap();
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::InvalidInput,
                    ..
                }
            ),
            "expected InvalidInput for {thing} {act} {args}, got {reply:?}"
        );
    }
    assert!(backend.executed().is_empty());
}

#[test]
fn an_oversized_batch_act_returns_invalid_input_before_asking_fulcrum() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let cred = PeerCred {
        pid: 9006,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let long_pkg = "a".repeat(120);
    let pkgs: Vec<String> = (0..MAX_PACKAGES_PER_ACT).map(|i| format!("{long_pkg}-{i}")).collect();
    let acts: Vec<RootAct> = (0..MAX_BATCH_ACTS)
        .map(|_| RootAct::Action {
            thing: "software".into(),
            act: "install".into(),
            args: json!({ "packages": pkgs, "sync": false }),
        })
        .collect();
    let reply = exchange_pair(cred, PERSON_UID, &backend, RootRequest::Batch { acts, thread_id: None }).unwrap();
    assert!(
        matches!(
            reply,
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ),
        "expected InvalidInput for oversized batch act, got {reply:?}"
    );
    assert!(backend.executed().is_empty());
}

#[test]
fn an_updates_ask_shows_xbpss_own_command_first_unless_xbps_is_on_hold() {
    let whole = "/usr/bin/xbps-install -Suy";
    let first = "/usr/bin/xbps-install -Suy xbps";
    for (xbps_on_hold, commands) in [(false, vec![first, whole]), (true, vec![whole])] {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        backend.xbps_on_hold = xbps_on_hold;
        let request = RootRequest::Act {
            act: RootAct::software_update(),
            thread_id: None,
        };
        let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
        let asked = backend.asked_acts.lock().unwrap().clone();
        let [AskAct::One(words)] = asked.as_slice() else {
            panic!("{asked:?}");
        };
        let shown: Vec<_> = words.rows.iter().map(|row| row.value.as_str()).collect();
        assert_eq!(shown, commands);
    }
}

#[test]
fn an_act_is_bounded_by_its_words_not_by_how_long_their_json_is() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Refused;
    let cred = PeerCred {
        pid: 9007,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let argv = std::iter::once("/usr/bin/true".to_string())
        .chain((0..40).map(|_| "\\".repeat(1000)))
        .collect();
    let request = RootRequest::Act {
        act: RootAct::Command { argv, cwd: "/".into() },
        thread_id: None,
    };
    let reply = exchange_pair(cred, PERSON_UID, &backend, request).unwrap();
    let asked = backend.asked_acts.lock().unwrap().clone();
    let [act] = asked.as_slice() else {
        panic!("the act was not asked: {reply:?}");
    };
    assert!(act.words_bytes() < 128 * 1024);
    assert!(serde_json::to_vec(act).unwrap().len() > 128 * 1024);
    assert!(
        matches!(
            &reply,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                ..
            }
        ),
        "{reply:?}"
    );
}

#[test]
fn an_act_whose_words_fit_but_whose_ask_overflows_fulcrums_frame_is_refused_before_any_ask() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let cred = PeerCred {
        pid: 9008,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let command = || RootAct::Command {
        argv: vec!["/usr/bin/true".into(), "\\".repeat(2020)],
        cwd: "/".into(),
    };
    let act = ResolvedPlan::Batch(
        (0..MAX_BATCH_ACTS)
            .map(|_| ResolvedAct::resolve(&command(), &|| false).unwrap())
            .collect(),
    )
    .ask_act();
    assert!(act.words_bytes() <= 128 * 1024, "{}", act.words_bytes());
    assert!(serde_json::to_vec(&act).unwrap().len() > 256 * 1024);

    let request = RootRequest::Batch {
        acts: (0..MAX_BATCH_ACTS).map(|_| command()).collect(),
        thread_id: None,
    };
    let reply = exchange_pair(cred, PERSON_UID, &backend, request).unwrap();
    match &reply {
        RootReply::Error {
            code: RootErrorCode::InvalidInput,
            message,
        } => assert!(message.contains("frame"), "{message}"),
        other => panic!("expected the act to be refused, got {other:?}"),
    }
    assert!(backend.asked_acts.lock().unwrap().is_empty());
    assert!(backend.executed().is_empty());
}

/// A start, stop, or restart reaches Fulcrum as its exact act, `sv` and
/// the service's path included, and runs only on a yes to those bytes
/// (#587).
#[test]
fn a_service_act_runs_only_on_fulcrums_yes_to_its_exact_act() {
    let cred = PeerCred {
        pid: 9020,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    for (act, verb, title, sentence) in [
        (
            "start",
            ServiceAct::Start,
            "Start a service",
            "runit starts the service.",
        ),
        (
            "stop",
            ServiceAct::Stop,
            "Stop a service",
            "The service stops until it is started again or the machine restarts.",
        ),
        (
            "restart",
            ServiceAct::Restart,
            "Restart a service",
            "The service stops and starts again.",
        ),
    ] {
        let expected_act = AskAct::One(ActWords {
            title: title.into(),
            sentence: Some(sentence.into()),
            rows: vec![
                ActRow::machine("Service", "crowbar-pipewire"),
                ActRow::machine("Command", format!("/usr/bin/sv {act} /var/service/crowbar-pipewire")),
            ],
        });
        for decision in [FulcrumAskDecision::No, FulcrumAskDecision::Yes] {
            let expected = expected_act.clone();
            let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
                let FulcrumAskRequest::Ask { id, caller, act, .. } = req else {
                    panic!("expected ask request, got {req:?}");
                };
                assert_eq!(caller, "person");
                assert_eq!(act, expected);
                framed
                    .write_frame(&FulcrumAskReply::Ask {
                        id,
                        decision,
                        reason: None,
                        act,
                    })
                    .unwrap();
            });
            let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
            backend.fulcrum_socket = Some(sock.0.clone());
            let req = service_request(act, json!({ "name": "crowbar-pipewire" }));
            let (_, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
            fulcrum.join().unwrap();
            if decision == FulcrumAskDecision::Yes {
                assert!(matches!(reply, RootReply::Ok { .. }), "{act}: {reply:?}");
                assert_eq!(
                    backend.executed(),
                    vec![ResolvedAct::Service {
                        verb,
                        name: "crowbar-pipewire".into()
                    }]
                );
            } else {
                assert!(
                    matches!(
                        reply,
                        RootReply::Error {
                            code: RootErrorCode::PermissionDenied,
                            ..
                        }
                    ),
                    "{act}: {reply:?}"
                );
                assert!(backend.executed().is_empty(), "{act}: a no must run nothing");
            }
        }
    }

    let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
        let FulcrumAskRequest::Ask { id, act, .. } = req else {
            panic!("expected ask request, got {req:?}");
        };
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act: serde_json::from_str(&serde_json::to_string(&act).unwrap().replace("crowbar-pipewire", "sshd"))
                    .unwrap(),
            })
            .unwrap();
    });
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.fulcrum_socket = Some(sock.0.clone());
    let req = service_request("stop", json!({ "name": "crowbar-pipewire" }));
    let (_, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
    fulcrum.join().unwrap();
    assert!(
        matches!(
            reply,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                ..
            }
        ),
        "{reply:?}"
    );
    assert!(backend.executed().is_empty());
}

/// A thread's service act is asked for as that thread's, over the Agent's
/// surface, and waits there like any other of its acts (#587).
#[test]
fn a_threads_service_act_is_asked_for_as_the_threads() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.ask_outcome = AskOutcome::Refused;
    let cred = PeerCred {
        pid: 9022,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let reply = exchange_pair(
        cred,
        PERSON_UID,
        &backend,
        service_request("restart", json!({ "name": "sshd" })),
    )
    .unwrap();
    assert!(matches!(reply, RootReply::Error { .. }), "{reply:?}");
    assert_eq!(
        backend.asked_as(),
        vec![CallerIdentity::Thread {
            thread_id: "t-0123456789ab".into()
        }]
    );
    assert!(backend.executed().is_empty());
}

fn titles(act: &AskAct) -> Vec<String> {
    match act {
        AskAct::One(one) => vec![one.title.clone()],
        AskAct::Batch(batch) => std::iter::once(batch.title.clone())
            .chain(batch.acts.iter().map(|act| act.title.clone()))
            .collect(),
    }
}
