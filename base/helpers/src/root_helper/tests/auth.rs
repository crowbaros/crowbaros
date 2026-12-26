use super::super::acts::{ResolvedAct, ServiceAct};
use super::super::fulcrum::AskOutcome;
use super::super::session::{serve_connection, serve_one};
use super::super::{AtomicSlot, MAX_THREAD_ACTS, parse_args};
use super::{
    FakeBackend, OTHER_UID, PERSON_UID, SHELL_UID, TempSocket, exchange_pair, exchange_stream, install_request,
    patience, service_request, thread_cred,
};
use crate::sys;
use crowbar_ipc::cgroup::{DEFAULT_LEVER_CGROUP_DIR, DEFAULT_LEVER_CGROUP_PATH};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::peer::PeerCred;
use crowbar_ipc::root_helper::{
    CallerIdentity, DEFAULT_SOCKET_PATH, MAX_REPLY_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply,
    RootRequest,
};
use serde_json::json;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn refuses_crowbar_shell_root_and_other_accounts() {
    let backend = FakeBackend::new("0::/user.slice/user-1003.slice/session-1.scope\n");
    let list_req = RootRequest::Act {
        act: RootAct::Action {
            thing: "snapshots".into(),
            act: "list".into(),
            args: json!({}),
        },
        thread_id: None,
    };

    for wrong_uid in [SHELL_UID, 0, OTHER_UID, 2000] {
        let cred = PeerCred {
            pid: 4242,
            uid: wrong_uid,
            gid: wrong_uid,
        };
        let err = exchange_pair(cred, PERSON_UID, &backend, list_req.clone()).unwrap_err();
        assert!(
            matches!(err, FrameError::Closed | FrameError::Io(_)),
            "expected immediate refusal for uid {wrong_uid}, got {err:?}"
        );
    }
    assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
    let events = backend.events();
    assert_eq!(events.len(), 4);
    assert!(
        events
            .iter()
            .all(|e| e.outcome == "refused:wrong_uid" && e.caller.is_none())
    );

    let sock = TempSocket::new("refuse");
    let listener = UnixListener::bind(&sock.0).unwrap();
    let req_clone = list_req.clone();
    let path_clone = sock.0.clone();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::connect_before(&path_clone, MAX_REPLY_FRAME, deadline)?;
        framed.handshake_before(PROTOCOL_VERSION, deadline)?;
        framed.write_frame_before(&req_clone, deadline)?;
        framed.read_frame_before::<RootReply>(deadline)
    });
    serve_one(&listener, sys::uid() + 1, &backend);
    let err = client.join().unwrap().unwrap_err();
    assert!(matches!(err, FrameError::Closed | FrameError::Io(_)), "{err:?}");
    assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
}

#[test]
fn attributes_thread_cgroup_to_thread_and_non_thread_to_person() {
    let person_cred = PeerCred {
        pid: 1234,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };

    let thread_backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab/worker\n");
    let reply = exchange_pair(
        person_cred,
        PERSON_UID,
        &thread_backend,
        RootRequest::Status { thread_id: None },
    )
    .unwrap();
    assert_eq!(
        reply,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            },
        }
    );
    let reply_conflict_tag = exchange_pair(
        person_cred,
        PERSON_UID,
        &thread_backend,
        RootRequest::Status {
            thread_id: Some("t-ffffffffffff".into()),
        },
    )
    .unwrap();
    assert_eq!(
        reply_conflict_tag,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            },
        }
    );
    let recorded = thread_backend.events();
    assert_eq!(
        recorded[0].caller,
        Some(CallerIdentity::Thread {
            thread_id: "t-0123456789ab".into()
        })
    );
    assert_eq!(
        recorded[1].caller,
        Some(CallerIdentity::Thread {
            thread_id: "t-0123456789ab".into()
        })
    );

    let person_backend = FakeBackend::new("0::/user.slice/user-1003.slice/session-1.scope\n");
    let reply_person = exchange_pair(
        person_cred,
        PERSON_UID,
        &person_backend,
        RootRequest::Status {
            thread_id: Some("t-spoofed12345".into()),
        },
    )
    .unwrap();
    assert_eq!(
        reply_person,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Person,
        }
    );
    assert_eq!(person_backend.events()[0].caller, Some(CallerIdentity::Person));

    let lever_backend = FakeBackend::new("0::/crowbar-lever/lever\n");
    let reply_lever_tagged = exchange_pair(
        person_cred,
        PERSON_UID,
        &lever_backend,
        RootRequest::Status {
            thread_id: Some("t-abcdef012345".into()),
        },
    )
    .unwrap();
    assert_eq!(
        reply_lever_tagged,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Thread {
                thread_id: "t-abcdef012345".into()
            },
        }
    );
    let reply_lever_untagged = exchange_pair(
        person_cred,
        PERSON_UID,
        &lever_backend,
        RootRequest::Status {
            thread_id: Some(String::new()),
        },
    )
    .unwrap();
    assert_eq!(
        reply_lever_untagged,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Person,
        }
    );

    let mut fallback_backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    fallback_backend.threads_dir_exists = false;
    let reply_fallback = exchange_pair(
        person_cred,
        PERSON_UID,
        &fallback_backend,
        RootRequest::Status {
            thread_id: Some("t-fallback1234".into()),
        },
    )
    .unwrap();
    assert_eq!(
        reply_fallback,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Thread {
                thread_id: "t-fallback1234".into()
            },
        }
    );

    let bad_tag = exchange_pair(
        person_cred,
        PERSON_UID,
        &lever_backend,
        RootRequest::Status {
            thread_id: Some("../escape".into()),
        },
    )
    .unwrap();
    assert!(matches!(
        bad_tag,
        RootReply::Error {
            code: RootErrorCode::InvalidInput,
            ..
        }
    ));
    let bad_tag_in_thread = exchange_pair(
        person_cred,
        PERSON_UID,
        &thread_backend,
        RootRequest::Status {
            thread_id: Some("../escape".into()),
        },
    )
    .unwrap();
    assert_eq!(
        bad_tag_in_thread,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            },
        }
    );
    let bad_tag_as_person = exchange_pair(
        person_cred,
        PERSON_UID,
        &person_backend,
        RootRequest::Status {
            thread_id: Some("../escape".into()),
        },
    )
    .unwrap();
    assert_eq!(
        bad_tag_as_person,
        RootReply::Status {
            version: PROTOCOL_VERSION,
            caller: CallerIdentity::Person,
        }
    );
}

#[test]
fn lists_snapshots_over_real_socket_and_records_caller() {
    let sock = TempSocket::new("list");
    let listener = UnixListener::bind(&sock.0).unwrap();
    let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    let path_clone = sock.0.clone();

    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::connect_before(&path_clone, MAX_REPLY_FRAME, deadline).unwrap();
        framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
        framed
            .write_frame_before(
                &RootRequest::Act {
                    act: RootAct::Action {
                        thing: "snapshots".into(),
                        act: "list".into(),
                        args: json!({}),
                    },
                    thread_id: None,
                },
                deadline,
            )
            .unwrap();
        framed.read_frame_before::<RootReply>(deadline).unwrap()
    });

    serve_one(&listener, sys::uid(), &backend);
    let reply = client.join().unwrap();
    assert_eq!(
        reply,
        RootReply::Ok {
            result: json!({
                "snapshots": [{
                    "label": "before-upgrade",
                    "created": "2026-12-04 10:00:00 +0000",
                    "exclusive_bytes": 4096
                }],
                "pending": null
            })
        }
    );
    assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 1);
    let events = backend.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].caller, Some(CallerIdentity::Person));
    assert_eq!(events[0].op, "act:snapshots.list");
    assert_eq!(events[0].outcome, "ok");
}

#[test]
fn refuses_root_actions_outside_this_slice_with_reasons_before_any_ask() {
    let person_cred = PeerCred {
        pid: 5555,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let backend = FakeBackend::new("0::/crowbar-lever/threads/t-112233445566\n");

    let refused_requests = [
        RootRequest::Act {
            act: RootAct::Action {
                thing: "snapshots".into(),
                act: "rollback".into(),
                args: json!({"label": "before"}),
            },
            thread_id: None,
        },
        RootRequest::Act {
            act: RootAct::Action {
                thing: "power".into(),
                act: "reboot".into(),
                args: json!({}),
            },
            thread_id: None,
        },
        RootRequest::Batch {
            acts: vec![
                RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                RootAct::Command {
                    argv: vec!["/usr/bin/true".into()],
                    cwd: "/".into(),
                },
            ],
            thread_id: None,
        },
    ];

    for req in refused_requests {
        let reply = exchange_pair(person_cred, PERSON_UID, &backend, req).unwrap();
        match reply {
            RootReply::Error { code, message } => {
                assert_eq!(code, RootErrorCode::PermissionDenied);
                assert!(
                    message.contains("does not carry out"),
                    "expected clear refusal reason, got: {message}"
                );
            }
            other => panic!("expected PermissionDenied refusal, got {other:?}"),
        }
    }
    assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
    assert!(
        backend.asked_as().is_empty(),
        "nothing outside this slice reaches Fulcrum"
    );
    let events = backend.events();
    assert_eq!(events.len(), 3);
    assert!(events.iter().all(|e| {
        e.caller
            == Some(CallerIdentity::Thread {
                thread_id: "t-112233445566".into(),
            })
            && e.outcome.starts_with("refused:")
    }));
}

#[test]
fn rejects_extra_args_bad_json_and_wrong_protocol_version() {
    let person_cred = PeerCred {
        pid: 7777,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");

    let extra_args = exchange_pair(
        person_cred,
        PERSON_UID,
        &backend,
        RootRequest::Act {
            act: RootAct::Action {
                thing: "snapshots".into(),
                act: "list".into(),
                args: json!({"extra": true}),
            },
            thread_id: None,
        },
    )
    .unwrap();
    assert!(matches!(
        extra_args,
        RootReply::Error {
            code: RootErrorCode::InvalidInput,
            ..
        }
    ));

    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        framed.handshake_before(99, deadline)
    });
    serve_connection(server_stream, person_cred, PERSON_UID, &backend);
    assert!(client.join().unwrap().is_err());

    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
        framed
            .write_frame_before(&json!({"op": "unknown_op"}), deadline)
            .unwrap();
        framed.read_frame_before::<RootReply>(deadline).unwrap()
    });
    serve_connection(server_stream, person_cred, PERSON_UID, &backend);
    assert!(matches!(
        client.join().unwrap(),
        RootReply::Error {
            code: RootErrorCode::InvalidInput,
            ..
        }
    ));
}

#[test]
fn cli_args_parse_defaults_and_overrides() {
    let def = parse_args(&[]).unwrap();
    assert_eq!(def.socket, PathBuf::from(DEFAULT_SOCKET_PATH));
    assert_eq!(def.person_uid, crate::PERSON_UID);
    assert_eq!(def.cgroup_dir, PathBuf::from(DEFAULT_LEVER_CGROUP_DIR));
    assert_eq!(def.lever_subtree, DEFAULT_LEVER_CGROUP_PATH);
    assert_eq!(def.yolo_rule, PathBuf::from("/etc/sudoers.d/90-crowbaros-yolo"));

    let args: Vec<String> = [
        "--socket",
        "/tmp/test-root.sock",
        "--person-uid",
        "1050",
        "--cgroup-dir",
        "/sys/fs/cgroup/test-lever",
        "--fulcrum-socket",
        "/tmp/test-fulcrum.sock",
        "--yolo-rule",
        "/tmp/test-sudoers.d/90-yolo",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let custom = parse_args(&args).unwrap();
    assert_eq!(custom.socket, PathBuf::from("/tmp/test-root.sock"));
    assert_eq!(custom.person_uid, 1050);
    assert_eq!(custom.cgroup_dir, PathBuf::from("/sys/fs/cgroup/test-lever"));
    assert_eq!(custom.lever_subtree, "/test-lever");
    assert_eq!(custom.fulcrum_socket, PathBuf::from("/tmp/test-fulcrum.sock"));
    assert_eq!(custom.yolo_rule, PathBuf::from("/tmp/test-sudoers.d/90-yolo"));

    assert!(parse_args(&["--bogus".into()]).is_err());
    assert!(parse_args(&["--yolo-rule".into(), String::new()]).is_err());
    assert!(parse_args(&["--yolo-rule".into(), "/".into()]).is_err());
    assert!(parse_args(&["--cgroup-dir".into(), "/tmp/not-cgroup".into()]).is_err());
}

#[test]
fn threads_acts_keep_room_for_the_persons_own() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.ask_outcome = AskOutcome::Approved;
    backend.thread_acts.store(MAX_THREAD_ACTS, Ordering::Release);
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, install_request("jq", None)).unwrap();
    assert!(
        matches!(&reply, RootReply::Error { code: RootErrorCode::Unavailable, message } if message.contains("under way already")),
        "{reply:?}"
    );
    assert!(backend.asked_as().is_empty(), "the thread's act reached Fulcrum");

    let mut person = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    person.ask_outcome = AskOutcome::Approved;
    person.thread_acts.store(MAX_THREAD_ACTS, Ordering::Release);
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &person, install_request("jq", None)).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert_eq!(person.thread_acts.load(Ordering::Acquire), MAX_THREAD_ACTS);
}

/// Stopping or restarting a service Base keeps up is refused with the
/// reason before any ask, from the person, a thread, or a batch, and never
/// runs. Starting one goes to the ask (#587).
#[test]
fn a_service_base_keeps_up_is_refused_before_the_ask_and_never_runs() {
    let person = PeerCred {
        pid: 9021,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    for cgroup in [
        "0::/user.slice/user-1003.slice\n",
        "0::/crowbar-lever/threads/t-0123456789ab\n",
    ] {
        let mut backend = FakeBackend::new(cgroup);
        backend.ask_outcome = AskOutcome::Approved;
        for (name, _) in crowbar_ipc::root_helper::KEPT_UP_SERVICES {
            for act in ["stop", "restart", "disable"] {
                let reply = exchange_pair(
                    person,
                    PERSON_UID,
                    &backend,
                    service_request(act, json!({ "name": name })),
                )
                .unwrap();
                let RootReply::Error { code, message } = reply else {
                    panic!("{act} {name} must be refused, got {reply:?}");
                };
                assert_eq!(code, RootErrorCode::PermissionDenied, "{act} {name}");
                assert!(message.contains(&format!("Base keeps '{name}' up")), "{message}");
            }
        }
        let batch = RootRequest::Batch {
            acts: vec![
                RootAct::Action {
                    thing: "services".into(),
                    act: "restart".into(),
                    args: json!({ "name": "crowbar-pipewire" }),
                },
                RootAct::Action {
                    thing: "services".into(),
                    act: "stop".into(),
                    args: json!({ "name": "crowbar-compositor" }),
                },
            ],
            thread_id: None,
        };
        let reply = exchange_pair(person, PERSON_UID, &backend, batch).unwrap();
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
        assert!(backend.asked_as().is_empty(), "no refused act may reach Fulcrum");
        assert!(backend.executed().is_empty(), "no refused act may run");
        let events = backend.events();
        assert!(events.iter().any(|e| e.outcome == "refused:kept_up"), "{events:?}");

        let (_, reply) = exchange_stream(
            person,
            PERSON_UID,
            &backend,
            service_request("start", json!({ "name": "crowbar-lever" })),
        )
        .unwrap();
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
        assert_eq!(backend.asked_as().len(), 1);
        assert_eq!(
            backend.executed(),
            vec![ResolvedAct::Service {
                verb: ServiceAct::Start,
                name: "crowbar-lever".into()
            }]
        );
    }
}

#[test]
fn bad_or_missing_services_are_rejected_before_asking_fulcrum() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let cred = PeerCred {
        pid: 9023,
        uid: PERSON_UID,
        gid: PERSON_UID,
    };
    for (act, args) in [
        ("stop", json!({})),
        ("stop", json!({ "name": 7 })),
        ("stop", json!({ "name": "../sshd" })),
        ("stop", json!({ "name": "/var/service/sshd" })),
        ("stop", json!({ "name": "-r" })),
        ("start", json!({ "name": "sshd", "force": true })),
        ("restart", json!(["sshd"])),
        ("start", json!({ "name": "no-such-service" })),
        ("enable", json!({ "name": "no-such-service" })),
        ("enable", json!({ "name": "../sv/tor" })),
        ("disable", json!({ "name": "tor" })),
    ] {
        let reply = exchange_pair(cred, PERSON_UID, &backend, service_request(act, args.clone())).unwrap();
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::InvalidInput,
                    ..
                }
            ),
            "{act} {args}: {reply:?}"
        );
    }
    assert!(backend.asked_as().is_empty());
    assert!(backend.executed().is_empty());
}

#[test]
fn atomic_slot_enforces_limit_and_releases_on_drop() {
    let counter = Arc::new(AtomicUsize::new(0));
    let first = AtomicSlot::try_acquire(&*counter, 2).unwrap();
    let second = AtomicSlot::try_acquire(Arc::clone(&counter), 2).unwrap();
    assert_eq!(counter.load(Ordering::Acquire), 2);
    assert!(AtomicSlot::try_acquire(&*counter, 2).is_none());
    drop(first);
    assert_eq!(counter.load(Ordering::Acquire), 1);
    let third = AtomicSlot::try_acquire(&*counter, 2).unwrap();
    assert_eq!(counter.load(Ordering::Acquire), 2);
    drop((second, third));
    assert_eq!(counter.load(Ordering::Acquire), 0);
}
