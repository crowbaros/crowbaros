use super::*;

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "crowbar-codex-{label}-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn join(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_paragraph_before_a_question_survives_any_split_between_deltas() {
    let message = "One detail.\n\n";
    for split in 0..=message.len() {
        let mut p = Protocol::default();
        p.text("main", false, &message[..split]);
        p.text("main", false, &message[split..]);
        assert!(matches!(p.answer_end, AnswerEnd::Paragraph), "split at {split}");
    }
}

#[test]
fn a_paragraph_after_a_question_survives_any_split_between_deltas() {
    let message = "\n\nReviewed.";
    for split in 0..=message.len() {
        let mut p = Protocol {
            answer_end: AnswerEnd::Question,
            ..Default::default()
        };
        p.text("main", false, &message[..split]);
        p.text("main", false, &message[split..]);
        let live: String = p
            .events
            .iter()
            .filter_map(|event| match event {
                Event::TextChunk { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(live, message, "split at {split}");
    }
}

#[test]
fn replay_and_identical_item_ids_in_two_sessions_do_not_mix() {
    let mut p = Protocol::default();
    let change = |path: &str| json!({"type":"fileChange","id":"x","changes":[{"path":path}]});
    p.item("main", false, &change("one"), false);
    p.item("child", true, &change("two"), false);
    p.item("child", true, &change("two"), true);
    p.item("child", true, &change("two"), true);
    assert_eq!(p.events.len(), 4);
    let edited = p.events.iter().filter_map(|event| match event {
        Event::FilesEdited { paths, .. } => Some(paths.as_slice()),
        _ => None,
    });
    assert_eq!(
        edited.collect::<Vec<_>>(),
        [[std::path::PathBuf::from("two")].as_slice()]
    );
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[&("main".into(), "x".into())][0]["path"], "one");
}

#[test]
fn a_failed_start_drops_the_launch_choices_before_the_session_is_used_again() {
    for work in [
        Work::Open {
            turn: 1,
            servers: Vec::new(),
            recovered: false,
        },
        Work::CheckPrompt(PromptCheck { turn: 1 }),
        Work::Send {
            message: "Read this".into(),
            input: json!([]),
        },
    ] {
        let sending = matches!(work, Work::Send { .. });
        let mut p = Protocol {
            turn: sending.then_some(1),
            work: Some(work),
            launch: Some(LaunchSession {
                mode: "read-only".into(),
                model: "writer".into(),
                effort: Some("high".into()),
                configured_access: false,
            }),
            ..Default::default()
        };
        p.fail("Could not start");
        if sending {
            assert!(matches!(
                p.events.as_slice(),
                [Event::PromptFinished {
                    turn: 1,
                    outcome: TurnOutcome::Failed(_),
                    ..
                }]
            ));
        } else {
            assert!(matches!(p.events.as_slice(), [Event::SessionFailed { turn: 1, .. }]));
        }
        assert!(p.launch.is_none());
    }
}

#[test]
fn only_an_explicit_start_refusal_rules_out_prompt_delivery() {
    let mut codex = test_codex("cat > /dev/null", None);
    codex.protocol.turn = Some(1);
    for (code, result, refused) in [
        (-32600, Value::Null, true),
        (-32601, Value::Null, true),
        (-32602, Value::Null, true),
        (-32603, Value::Null, false),
        (-32602, json!({"turn":{"id":"sent"}}), false),
    ] {
        let error = json!({"code":code,"message":"Could not start."});
        let failure = codex.reply(1, Pending::Turn(1), result, Some(error)).unwrap_err();
        assert_eq!(failure.prompt_refused, refused, "{code}");
    }
    codex.protocol.turn_id = Some("started".into());
    let error = json!({"code":-32602,"message":"Could not start."});
    let failure = codex.reply(1, Pending::Turn(1), Value::Null, Some(error)).unwrap_err();
    assert!(!failure.prompt_refused);
    finish_departing(Box::new(codex).stop());
}

#[test]
fn an_outstanding_prompt_check_uses_the_current_access_when_the_reply_arrives() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.session = Some("main".into());
    codex.protocol.mode = "unrestricted".into();
    codex.prepare_access("given:unrestricted", None);
    assert!(codex.prepare_prompt_access(PromptCheck { turn: 2 }).is_pending());
    let access = Access::read(&json!({"config":{}})).unwrap().for_cwd("/tmp");
    let pending = Pending::Requirements(Box::new(access));
    codex.prepare_access("given:read-only", None);
    codex.reply(2, pending, json!({"requirements":null}), None).unwrap();
    assert_eq!(codex.session_current_mode("main"), Some("read-only"));
    let events = codex.on_readable();
    let [
        Event::AccessChanged {
            mode,
            session_id: Some(changed),
            ..
        },
        Event::PromptAccessReady {
            session_id, turn: 2, ..
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(mode, "read-only");
    assert_eq!(changed, "main");
    assert_eq!(session_id, changed);
    finish_departing(Box::new(codex).stop());
}

#[test]
fn a_prompt_that_fails_its_last_check_never_reaches_codex() {
    let mut codex = test_codex("cat > /dev/null", None);
    for checked in [1, 2] {
        codex.protocol.checked_prompt = Some(("session".into(), PromptCheck { turn: checked }));
        codex.send_prompt("t-1", 1, "session", None, PromptAttachments::default(), "Pair device");
        assert!(matches!(
            codex.protocol.events.pop(),
            Some(Event::PromptFinished { turn: 1, outcome: TurnOutcome::Failed(failure), .. }) if failure.prompt_refused
        ));
        assert!(codex.protocol.pending.is_empty());
    }
    finish_departing(Box::new(codex).stop());
}

#[test]
fn losing_the_turn_withdraws_an_unanswered_request_once() {
    let mut p = Protocol {
        turn: Some(1),
        ..Default::default()
    };
    p.offer_recovery();
    p.finish(TurnOutcome::Stopped);
    p.finish(TurnOutcome::Done);
    assert!(p.requests.is_empty());
    assert!(matches!(
        p.events.as_slice(),
        [
            Event::PermissionRequested { handle: 1, .. },
            Event::PermissionWithdrawn { handle: 1 },
            Event::PromptFinished {
                turn: 1,
                outcome: TurnOutcome::Stopped,
                ..
            }
        ]
    ));
}

fn test_codex(script: &str, capture: Option<&std::path::Path>) -> Codex {
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("sh");
    cmd.args(["-c", script, "_"]);
    if let Some(path) = capture {
        cmd.arg(path);
    }
    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let process = HarnessProcess::from_child("test", child).ok().unwrap();
    Codex {
        process,
        in_cgroup: false,
        unsaved: false,
        protocol: Protocol {
            initialized: true,
            thread: "t-1".into(),
            cwd: "/tmp".into(),
            ..Default::default()
        },
    }
}

fn finish_departing(mut departing: Vec<Departing>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !departing.is_empty() {
        assert!(Instant::now() < deadline, "departing process never ended");
        departing.retain_mut(|d| {
            let before = d.deadline().checked_sub(Duration::from_millis(1)).unwrap();
            d.advance(before).is_none()
        });
        if !departing.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn flush_writes(codex: &mut Codex) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while codex.wants_write() {
        assert!(Instant::now() < deadline, "stdin write never drained");
        assert!(codex.on_writable());
        if codex.wants_write() {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[test]
fn codex_streams_reasoning_command_output_and_structured_compaction_without_generic_act() {
    let mut codex_proto = Protocol {
        thread: "t-1".into(),
        session: Some("s-1".into()),
        turn: Some(1),
        turn_id: Some("turn-1".into()),
        ..Default::default()
    };
    codex_proto.item_notification(
        "s-1",
        false,
        "item/started",
        &json!({"item":{"type":"contextCompaction","id":"cmp-1"}}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/completed",
        &json!({"item":{"type":"contextCompaction","id":"cmp-1","status":"completed"}}),
    );
    assert!(
        !codex_proto.events.iter().any(|e| matches!(e, Event::Act { .. })),
        "contextCompaction must not emit a generic act: {:?}",
        codex_proto.events
    );
    assert!(
        codex_proto.events.iter().any(|e| matches!(
            e,
            Event::Compaction {
                status: crate::harness::CompactionStatus::InProgress,
                id: Some(id),
                ..
            } if id == "cmp-1"
        )),
        "{:?}",
        codex_proto.events
    );
    assert!(
        codex_proto.events.iter().any(|e| matches!(
            e,
            Event::Compaction {
                status: crate::harness::CompactionStatus::Completed,
                id: Some(id),
                ..
            } if id == "cmp-1"
        )),
        "{:?}",
        codex_proto.events
    );

    codex_proto.events.clear();
    codex_proto.item_notification(
        "s-1",
        false,
        "item/completed",
        &json!({"item":{"type":"reasoning","id":"r-1","summary":["Inspecting state","Checking tests"]}}),
    );
    assert!(
        matches!(
            codex_proto.events.as_slice(),
            [Event::ThoughtChunk { harness_thought_id: Some(id), text, .. }]
                if id == "r-1" && text == "Inspecting state\nChecking tests"
        ),
        "{:?}",
        codex_proto.events
    );

    codex_proto.events.clear();
    codex_proto.item_notification(
        "s-1",
        false,
        "item/reasoning/summaryTextDelta",
        &json!({"itemId":"r-2","delta":"First part"}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/reasoning/summaryPartAdded",
        &json!({"itemId":"r-2"}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/reasoning/summaryTextDelta",
        &json!({"itemId":"r-2","delta":"Second part"}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/reasoning/textDelta",
        &json!({"itemId":"r-2","delta":"Raw chain"}),
    );
    codex_proto.item_notification(
        "s-1",
        true,
        "item/reasoning/summaryTextDelta",
        &json!({"itemId":"r-child","delta":"Child thought ignored"}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/completed",
        &json!({"item":{"type":"reasoning","id":"r-2","summary":["First part","Second part"]}}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/reasoning/summaryTextDelta",
        &json!({"itemId":"r-2","delta":"Late delta ignored"}),
    );
    assert_eq!(codex_proto.events.len(), 4, "{:?}", codex_proto.events);
    assert!(matches!(
        &codex_proto.events[0],
        Event::ThoughtChunk { harness_thought_id: Some(id), text, .. } if id == "r-2:summary" && text == "First part"
    ));
    assert!(matches!(
        &codex_proto.events[1],
        Event::ThoughtChunk { harness_thought_id: Some(id), text, .. } if id == "r-2:summary" && text == "\n"
    ));
    assert!(matches!(
        &codex_proto.events[2],
        Event::ThoughtChunk { harness_thought_id: Some(id), text, .. } if id == "r-2:summary" && text == "Second part"
    ));
    assert!(matches!(
        &codex_proto.events[3],
        Event::ThoughtChunk { harness_thought_id: Some(id), text, .. } if id == "r-2:raw" && text == "Raw chain"
    ));

    codex_proto.events.clear();
    codex_proto.item_notification(
        "s-1",
        false,
        "item/commandExecution/outputDelta",
        &json!({"itemId":"cmd-1","delta":"stdout line\n"}),
    );
    codex_proto.item_notification(
        "s-1",
        true,
        "item/commandExecution/outputDelta",
        &json!({"itemId":"cmd-child","delta":"child ignored\n"}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/completed",
        &json!({"item":{"type":"commandExecution","id":"cmd-1","command":"echo hi","status":"completed"}}),
    );
    codex_proto.item_notification(
        "s-1",
        false,
        "item/commandExecution/outputDelta",
        &json!({"itemId":"cmd-1","delta":"late ignored\n"}),
    );
    let command = r#"["s-1","turn-1","cmd-1"]"#;
    assert!(matches!(
        &codex_proto.events[0],
        Event::ActOutput { harness_call_id, text, .. } if harness_call_id == command && text == "stdout line\n"
    ));
    assert!(matches!(
        &codex_proto.events[1],
        Event::Act { harness_call_id, is_new: false, .. } if harness_call_id == command
    ));
    assert_eq!(
        codex_proto
            .events
            .iter()
            .filter(|e| matches!(e, Event::ActOutput { .. }))
            .count(),
        1
    );
}

#[test]
fn same_thread_id_matches_exact_independent_equivalence_classes() {
    let classes: &[&[&str]] = &[
        &["source-1", "SOURCE-1", "  source-1  ", "\tSoUrCe-1\n"],
        &[
            "550e8400-e29b-41d4-a716-446655440000",
            "550E8400-E29B-41D4-A716-446655440000",
            "550e8400e29b41d4a716446655440000",
            "550E8400E29B41D4A716446655440000",
            "{550e8400-e29b-41d4-a716-446655440000}",
            "{550E8400-E29B-41D4-A716-446655440000}",
            "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
            "URN:UUID:550E8400-E29B-41D4-A716-446655440000",
            "urn:uuid:550e8400e29b41d4a716446655440000",
            "  {550e8400e29b41d4a716446655440000} ",
        ],
        &["550e8400-e29b-41d4-a716-446655440001"],
        &["550e8400-e29b-41d4-a716-44665544000g"],
        &["other-thread"],
        &["🦀🦀🦀🦀"],
        &["éééééééééé"],
    ];
    for (class_a, members_a) in classes.iter().enumerate() {
        for &a in *members_a {
            for (class_b, members_b) in classes.iter().enumerate() {
                for &b in *members_b {
                    assert_eq!(
                        fork::same_thread_id(a, b),
                        class_a == class_b,
                        "same_thread_id({a:?}, {b:?}) expected {}",
                        class_a == class_b
                    );
                }
            }
        }
    }
}

#[test]
fn fork_discard_id_invariants_hold_across_identities_provenance_and_known_sessions() {
    #[derive(Clone, Copy)]
    enum CandidateKind {
        Source,
        Sibling,
        Fresh,
    }

    let sources = [
        ("source-1", vec!["source-1", "SOURCE-1", "  source-1  "]),
        (
            "550e8400-e29b-41d4-a716-446655440000",
            vec![
                "550e8400-e29b-41d4-a716-446655440000",
                "550E8400-E29B-41D4-A716-446655440000",
                "550e8400e29b41d4a716446655440000",
                "{550E8400-E29B-41D4-A716-446655440000}",
                "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
            ],
        ),
    ];
    let sibling = "660e8400-e29b-41d4-a716-446655440001";
    let sibling_aliases = [
        sibling,
        "660E8400-E29B-41D4-A716-446655440001",
        "660e8400e29b41d4a716446655440001",
    ];
    let fresh_ids = ["fork-1", "770e8400-e29b-41d4-a716-446655440002"];

    for (source, source_aliases) in &sources {
        let known_sets: [Option<Vec<String>>; 3] =
            [None, Some(Vec::new()), Some(vec![(*source).into(), sibling.into()])];
        for known in &known_sets {
            let fork = crate::harness::NativeFork {
                session: (*source).into(),
                continuation_key: "key".into(),
                turns: Vec::new(),
                known_sessions: known.clone(),
            };
            for bad in [
                json!(null),
                json!("bad"),
                json!(42),
                json!([]),
                json!({"thread": null}),
                json!({"thread": "bad"}),
                json!({"thread": {"id": "", "forkedFromId": source}}),
                json!({"thread": {"id": "   ", "forkedFromId": source}}),
                json!({"thread": {"id": 42, "forkedFromId": source}}),
                json!({"thread": {"forkedFromId": source}}),
            ] {
                assert_eq!(fork::discard_id(&fork, &bad), None, "{bad}");
            }
            let candidates: Vec<(&str, CandidateKind)> = source_aliases
                .iter()
                .map(|&id| (id, CandidateKind::Source))
                .chain(sibling_aliases.iter().map(|&id| (id, CandidateKind::Sibling)))
                .chain(fresh_ids.iter().map(|&id| (id, CandidateKind::Fresh)))
                .collect();
            let origins: [(Option<Value>, bool); 7] = [
                (None, false),
                (Some(Value::Null), false),
                (Some(json!(source)), true),
                (Some(json!(source_aliases.last().copied().unwrap())), true),
                (Some(json!("other")), false),
                (Some(json!("")), false),
                (Some(json!(42)), false),
            ];
            for &(candidate, kind) in &candidates {
                for (origin, origin_ok) in &origins {
                    let mut thread = serde_json::Map::new();
                    thread.insert("id".into(), json!(candidate));
                    if let Some(origin_val) = origin {
                        thread.insert("forkedFromId".into(), origin_val.clone());
                    }
                    let reply = Value::Object(serde_json::Map::from_iter([("thread".into(), Value::Object(thread))]));
                    let got = fork::discard_id(&fork, &reply);
                    let expected = match (known, kind, *origin_ok) {
                        (Some(_), CandidateKind::Fresh, true) => Some(candidate),
                        (Some(list), CandidateKind::Sibling, true) if list.is_empty() => Some(candidate),
                        _ => None,
                    };
                    assert_eq!(got, expected, "source={source} known={known:?} reply={reply}");
                }
            }
        }
    }
}

#[test]
fn discard_deadline_reports_pending_wait_until_expired() {
    let mut p = Protocol::default();
    assert!(p.discard_timeout().is_none());
    assert!(!p.discard_timed_out());
    p.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::Archiving {
            session_id: "fork-1".into(),
            request_id: 1,
        },
        message: "failed".into(),
        after: AfterDiscard::Fail,
        deadline: Instant::now() + Duration::from_secs(60),
    });
    assert!(p.discard_timeout().is_some_and(|wait| !wait.is_zero()));
    assert!(!p.discard_timed_out());
    p.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::Archiving {
            session_id: "fork-1".into(),
            request_id: 1,
        },
        message: "failed".into(),
        after: AfterDiscard::Fail,
        deadline: Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap_or_else(Instant::now),
    });
    assert_eq!(p.discard_timeout(), Some(Duration::ZERO));
    assert!(p.discard_timed_out());
}

#[test]
fn own_session_ids_includes_fork_candidate_and_loading_session() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.session = Some("main-1".into());
    codex.protocol.loading = Some("loading-1".into());
    codex.protocol.fork_candidate = Some("candidate-1".into());
    codex.protocol.child("child-1", "main-1", None, None, None, None);
    let ids = codex.own_session_ids();
    assert!(ids.contains(&"main-1".to_string()));
    assert!(ids.contains(&"loading-1".to_string()));
    assert!(ids.contains(&"candidate-1".to_string()));
    assert!(ids.contains(&"child-1".to_string()));

    codex.protocol.fork_candidate = None;
    codex.protocol.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::AwaitingForkReply { open_id: 1 },
        message: "failed".into(),
        after: AfterDiscard::StopForAccess,
        deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
    });
    assert!(!codex.own_session_ids().contains(&"discard-1".to_string()));

    codex.protocol.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::AwaitingApproval {
            session_id: "discard-1".into(),
        },
        message: "failed".into(),
        after: AfterDiscard::Fail,
        deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
    });
    assert!(codex.own_session_ids().contains(&"discard-1".to_string()));

    codex.protocol.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::Archiving {
            session_id: "discard-2".into(),
            request_id: 2,
        },
        message: "failed".into(),
        after: AfterDiscard::Fail,
        deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
    });
    assert!(codex.own_session_ids().contains(&"discard-2".to_string()));
    assert!(!codex.own_session_ids().contains(&"discard-1".to_string()));

    finish_departing(Box::new(codex).stop());
}

#[test]
fn has_unresolved_session_open_tracks_session_creating_opens() {
    let mut codex = test_codex("cat >/dev/null", None);
    assert!(!codex.has_unresolved_session_open());

    let start_id = codex.call("thread/start", json!({}), Pending::Open);
    assert!(codex.has_unresolved_session_open());

    codex.protocol.loading = Some("resumed-1".into());
    assert!(!codex.has_unresolved_session_open());
    codex.protocol.loading = None;
    codex.protocol.pending.remove(&start_id);
    assert!(!codex.has_unresolved_session_open());

    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
    });
    assert!(!codex.has_unresolved_session_open());

    let open_id = codex.call("thread/fork", json!({}), Pending::Open);
    assert!(codex.has_unresolved_session_open());

    codex.protocol.fork_candidate = Some("fork-1".into());
    assert!(!codex.has_unresolved_session_open());

    codex.protocol.fork_candidate = None;
    codex.protocol.pending.remove(&open_id);
    assert!(!codex.has_unresolved_session_open());

    codex.protocol.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::AwaitingForkReply { open_id: 99 },
        message: "failed".into(),
        after: AfterDiscard::StopForAccess,
        deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
    });
    assert!(codex.has_unresolved_session_open());

    codex.protocol.discarding_fork = Some(ForkDiscard {
        phase: DiscardPhase::AwaitingApproval {
            session_id: "fork-1".into(),
        },
        message: "failed".into(),
        after: AfterDiscard::Fail,
        deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
    });
    assert!(!codex.has_unresolved_session_open());

    finish_departing(Box::new(codex).stop());
}

#[test]
fn a_live_session_keeps_the_request_lever_made_for_a_turn_and_takes_only_a_listed_mode_from_the_person() {
    let mode = "workspace-write+never";
    for (requested, turn, taken) in [
        ("given:workspace-write+never", Some(1), true),
        ("choose:workspace-write+never", Some(1), true),
        ("workspace-write/workspace-write+never", Some(1), true),
        ("unrestricted/workspace-write+never", Some(1), true),
        ("given:workspace-write+never", None, false),
    ] {
        let mut codex = test_codex("exec sleep 30", None);
        let access = Access::read(&json!({"config":{}})).unwrap().for_cwd("/tmp");
        codex.protocol.access = Some(access);
        codex.prepare_access(requested, None);
        codex.set_session_mode("t-1", turn, "main", mode);
        let events = &codex.protocol.events;
        let set = matches!(events.as_slice(), [Event::ModeSet { .. }]);
        assert_eq!(set, taken, "{requested} {turn:?} {events:?}");
        assert_eq!(codex.protocol.mode == mode, taken, "{requested} {turn:?}");
        assert_eq!(codex.protocol.requested, requested, "{turn:?}");
    }
}

fn codex_with_closed_stdin() -> Codex {
    let codex = test_codex("exec 0<&-; exec sleep 30", None);
    let mut pipe = [libc::pollfd {
        fd: codex.process.stdin_fd().unwrap(),
        events: 0,
        revents: 0,
    }];
    let deadline = Instant::now() + Duration::from_secs(5);
    while crate::sys::poll(&mut pipe, 100).unwrap() == 0 {
        assert!(Instant::now() < deadline, "stdin pipe still has a reader");
    }
    assert_ne!(pipe[0].revents & libc::POLLERR, 0);
    codex
}

#[test]
fn on_writable_epipe_during_fork_discard_preserves_verification_error() {
    let mut codex = codex_with_closed_stdin();
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard("fork-epipe".into(), "original fork failure".into(), AfterDiscard::Fail);
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-epipe", true);
    assert!(codex.wants_write());
    assert!(!codex.on_writable());
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(codex.has_pending_events());
    let events = codex.on_readable();
    assert!(
        matches!(
            events.as_slice(),
            [
                Event::UnknownUpdate { plain_text, .. },
                Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. },
                Event::Exited
            ] if plain_text.contains("ended before confirming") && message == "original fork failure"
        ),
        "{events:?}"
    );
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn a_read_only_codex_that_exits_at_once_says_why_even_when_the_write_fails_first() {
    let mut codex = codex_with_closed_stdin();
    codex.protocol.initialized = false;
    codex.protocol.limited = Some(review::Limited::new(crate::harness::LimitedSession {
        system_copy: false,
        cwd: "/tmp".into(),
        model: "sample".into(),
        effort: "high".into(),
        access: crowbar_protocol::lever::DelegateAccess::Commands,
        collaborate: false,
        delegates: false,
    }));
    codex.process.queue_line(&initialize());
    assert!(!codex.on_writable());
    assert!(codex.has_pending_events());
    let events = codex.on_readable();
    assert!(
        matches!(
            events.as_slice(),
            [Event::InitializeFailed { failure }, Event::Exited]
                if failure.message == crate::harness::task_failure::STOPPED
                    && failure.passing == Some(crowbar_protocol::lever::StartFailure::Exited)
        ),
        "{events:?}"
    );
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn a_helper_beside_an_unused_fork_ends_only_a_read_only_session() {
    for read_only in [false, true] {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.limited = read_only.then(|| {
            review::Limited::new(crate::harness::LimitedSession {
                system_copy: false,
                cwd: "/tmp".into(),
                model: "sample".into(),
                effort: "high".into(),
                access: crowbar_protocol::lever::DelegateAccess::Commands,
                collaborate: false,
                delegates: false,
            })
        });
        codex.request_fork_discard("fork-1".into(), "unused".into(), AfterDiscard::Reopen);
        codex.notification(
            "thread/started",
            &json!({"thread":{"id":"helper","parentThreadId":"fork-1"}}),
        );
        let after = &codex.protocol.discarding_fork.as_ref().unwrap().after;
        assert_eq!(*after == AfterDiscard::StopForAccess, read_only);
        assert_eq!(*after == AfterDiscard::Reopen, !read_only);
        Box::new(codex).kill_tree(&[]);
    }
}

#[test]
fn post_ready_failure_preserves_forked_session_until_discarded_or_forgotten() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.access = Some(
        Access::read(&json!({"config":{"sandbox_mode":"read-only","approval_policy":"never"}}))
            .unwrap()
            .for_cwd("/tmp")
            .for_limited("/tmp")
            .unwrap(),
    );
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
    });
    codex
        .ready(&json!({
            "thread": {"id": "fork-1", "cwd": "/tmp"},
            "cwd": "/tmp",
            "runtimeWorkspaceRoots": ["/tmp"],
            "activePermissionProfile": null,
            "model": "fixture",
            "reasoningEffort": "high",
            "approvalPolicy": "never",
            "approvalsReviewer": "user",
            "sandbox": {"type": "readOnly", "networkAccess": false}
        }))
        .unwrap();
    assert!(codex.forked_session("fork-1"));

    codex.protocol.work = Some(Work::CheckPrompt(PromptCheck { turn: 1 }));
    codex.protocol.fail("access check failed");
    assert!(codex.forked_session("fork-1"));

    codex.protocol.turn = Some(1);
    codex.protocol.work = Some(Work::Send {
        message: "hi".into(),
        input: json!([]),
    });
    codex.protocol.fail("send failed");
    assert!(codex.forked_session("fork-1"));

    codex.forget_session("t-1");
    assert!(!codex.forked_session("fork-1"));

    codex.protocol.session = Some("fork-2".into());
    codex.protocol.forked = true;
    assert!(codex.forked_session("fork-2"));
    codex.request_fork_discard("fork-2".into(), "discarded".into(), AfterDiscard::Fail);
    assert!(!codex.forked_session("fork-2"));

    finish_departing(Box::new(codex).stop());
}

#[test]
fn stop_flushes_exact_unflushed_fork_archives_without_flushing_unrelated_writes() {
    let dir = TempDir::new("stop");

    let case_a = dir.join("a.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_a));
    codex.protocol.fork_candidate = Some("fork-a".into());
    assert_eq!(codex.pending_fork_discard(), Some("fork-a"));
    codex.resolve_fork_discard("fork-a", true);
    assert!(codex.protocol.fork_candidate.is_none());
    assert!(codex.protocol.pending.is_empty());
    finish_departing(Box::new(codex).stop());
    let lines_a: Vec<Value> = std::fs::read_to_string(&case_a)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_a.len(), 1, "{lines_a:?}");
    assert_eq!(lines_a[0]["method"], "thread/archive");
    assert_eq!(lines_a[0]["params"]["threadId"], "fork-a");

    let case_b = dir.join("b.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_b));
    codex.request_fork_discard("fork-b".into(), "failed".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-b", true);
    finish_departing(Box::new(codex).stop());
    let lines_b: Vec<Value> = std::fs::read_to_string(&case_b)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_b.len(), 1, "{lines_b:?}");
    assert_eq!(lines_b[0]["method"], "thread/archive");
    assert_eq!(lines_b[0]["params"]["threadId"], "fork-b");

    let case_c = dir.join("c.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_c));
    codex.call("turn/start", json!({"threadId": "main"}), Pending::Turn(1));
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&case_c).unwrap().is_empty());

    let case_d = dir.join("d.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_d));
    codex.protocol.fork_candidate = Some("fork-d".into());
    codex.resolve_fork_discard("fork-d", true);
    assert!(codex.protocol.pending.is_empty());
    flush_writes(&mut codex);
    assert!(!codex.protocol.fork_archive_unflushed);
    codex.call("turn/start", json!({"threadId": "main"}), Pending::Turn(1));
    finish_departing(Box::new(codex).stop());
    let lines_d: Vec<Value> = std::fs::read_to_string(&case_d)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_d.len(), 1, "{lines_d:?}");
    assert_eq!(lines_d[0]["method"], "thread/archive");
    assert_eq!(lines_d[0]["params"]["threadId"], "fork-d");

    let case_e = dir.join("e.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_e));
    codex.request_fork_discard("fork-e".into(), "failed".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-e", true);
    codex.forget_session("t-1");
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(codex.protocol.pending.is_empty());
    assert!(codex.protocol.fork_archive_unflushed);
    finish_departing(Box::new(codex).stop());
    let lines_e: Vec<Value> = std::fs::read_to_string(&case_e)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_e.len(), 1, "{lines_e:?}");
    assert_eq!(lines_e[0]["method"], "thread/archive");
    assert_eq!(lines_e[0]["params"]["threadId"], "fork-e");

    let case_f = dir.join("f.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_f));
    codex.protocol.fork_candidate = Some("fork-f".into());
    codex.resolve_fork_discard("fork-f", false);
    assert!(codex.protocol.fork_candidate.is_none());
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&case_f).unwrap().is_empty());

    let case_g = dir.join("g.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_g));
    codex.protocol.fork_candidate = Some("fork-unauthorized".into());
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&case_g).unwrap().is_empty());
}

#[test]
fn forget_session_prunes_stale_checks_and_discard_validates_request_id_and_response_shape() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.protocol.fork_candidate = Some("fork-old".into());
    let goal_id = codex.call(
        "thread/goal/get",
        json!({"threadId": "fork-old"}),
        Pending::ForkGoal(Box::new(json!({"thread": {"id": "fork-old"}}))),
    );
    let tools_id = codex.call(
        "mcpServerStatus/list",
        json!({"threadId": "fork-old"}),
        Pending::LimitedTools(Box::new(json!({"thread": {"id": "fork-old"}}))),
    );

    codex.forget_session("t-1");
    assert!(codex.protocol.fork_candidate.is_none());
    assert!(!codex.protocol.pending.contains_key(&goal_id));
    assert!(!codex.protocol.pending.contains_key(&tools_id));

    codex.receive(Frame {
        id: Some(json!(goal_id)),
        method: None,
        params: Value::Null,
        result: json!({"goal": null}),
        error: None,
    });
    codex.receive(Frame {
        id: Some(json!(tools_id)),
        method: None,
        params: Value::Null,
        result: json!({"data": [], "nextCursor": null}),
        error: None,
    });
    assert!(codex.protocol.events.is_empty());
    assert!(codex.protocol.session.is_none());

    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    let stale_archive_id = codex.call(
        "thread/archive",
        json!({"threadId": "fork-stale"}),
        Pending::DiscardFork,
    );
    codex.request_fork_discard("fork-new".into(), "second failure".into(), AfterDiscard::Fail);
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [Event::CheckForkDiscard { thread_id, session_id }] if thread_id == "t-1" && session_id == "fork-new"
    ));
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-new", true);
    let DiscardPhase::Archiving {
        request_id: new_archive_id,
        ..
    } = codex.protocol.discarding_fork.as_ref().unwrap().phase
    else {
        panic!("expected Archiving phase");
    };
    assert_ne!(stale_archive_id, new_archive_id);

    codex.receive(Frame {
        id: Some(json!(stale_archive_id)),
        method: None,
        params: Value::Null,
        result: json!({}),
        error: None,
    });
    assert!(codex.protocol.discarding_fork.is_some());
    assert!(codex.protocol.events.is_empty());

    codex.receive(Frame {
        id: Some(json!("srv-1")),
        method: Some("item/commandExecution/requestApproval".into()),
        params: json!({"threadId": "fork-new", "turnId": "1", "itemId": "cmd", "command": "pwd", "cwd": "/tmp"}),
        result: Value::Null,
        error: None,
    });
    assert!(codex.protocol.events.is_empty());
    assert!(codex.protocol.requests.is_empty());

    codex.receive(Frame {
        id: Some(json!(new_archive_id)),
        method: None,
        params: Value::Null,
        result: Value::Null,
        error: Some(json!({"code": -32603, "message": "archive failed"})),
    });
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::UnknownUpdate { plain_text, .. },
            Event::SessionFailed { turn: 2, failure: crate::harness::Failure { message, .. }, .. }
        ] if plain_text.contains("did not archive") && message == "second failure"
    ));

    for bad_result in [Value::Null, json!("not-an-object"), json!([]), json!(42)] {
        codex.protocol.events.clear();
        codex.protocol.work = Some(Work::Open {
            turn: 3,
            servers: Vec::new(),
            recovered: false,
        });
        codex.request_fork_discard("fork-malformed".into(), "malformed archive".into(), AfterDiscard::Fail);
        codex.protocol.events.clear();
        codex.resolve_fork_discard("fork-malformed", true);
        let DiscardPhase::Archiving {
            request_id: archive_id, ..
        } = codex.protocol.discarding_fork.as_ref().unwrap().phase
        else {
            panic!("expected Archiving phase");
        };
        codex.receive(Frame {
            id: Some(json!(archive_id)),
            method: None,
            params: Value::Null,
            result: bad_result.clone(),
            error: None,
        });
        assert!(codex.protocol.discarding_fork.is_none(), "{bad_result}");
        assert!(
            matches!(
                codex.protocol.events.as_slice(),
                [
                    Event::UnknownUpdate { plain_text, .. },
                    Event::SessionFailed { turn: 3, failure: crate::harness::Failure { message, .. }, .. }
                ] if plain_text.contains("did not archive") && message == "malformed archive"
            ),
            "{bad_result} {:?}",
            codex.protocol.events
        );
    }

    codex.protocol.events.clear();
    codex.protocol.work = Some(Work::Open {
        turn: 4,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-refused".into(),
        "owned by sibling".into(),
        AfterDiscard::StopForAccess,
    );
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-refused", false);
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(
        !codex
            .protocol
            .events
            .iter()
            .any(|e| matches!(e, Event::UnknownUpdate { .. }))
    );
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::AccessChanged { .. },
            Event::SessionFailed { turn: 4, failure: crate::harness::Failure { message, .. }, .. },
            Event::Exited
        ] if message == "owned by sibling"
    ));
    assert!(codex.fault().is_some(), "Codex did not end by itself");

    codex.protocol.events.clear();
    codex.protocol.work = Some(Work::Open {
        turn: 5,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-access".into(),
        "access changed".into(),
        AfterDiscard::StopForAccess,
    );
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-access", true);
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    let exited_count = codex
        .protocol
        .events
        .iter()
        .filter(|e| matches!(e, Event::Exited))
        .count();
    assert_eq!(exited_count, 1, "{:?}", codex.protocol.events);
    assert!(
        codex
            .protocol
            .events
            .iter()
            .any(|e| matches!(e, Event::AccessChanged { .. }))
    );
    assert!(
        codex
            .protocol
            .events
            .iter()
            .any(|e| matches!(e, Event::SessionFailed { turn: 5, failure: crate::harness::Failure { message, .. }, .. } if message == "access changed"))
    );

    codex.protocol.events.clear();
    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
    });
    codex.protocol.work = Some(Work::Open {
        turn: 6,
        servers: Vec::new(),
        recovered: false,
    });
    let open_id = codex.call("thread/fork", json!({}), Pending::Open);
    codex.receive(Frame {
        id: Some(json!(open_id)),
        method: None,
        params: Value::Null,
        result: json!("not-an-object"),
        error: None,
    });
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [Event::SessionFailed { turn: 6, .. }]
    ));

    finish_departing(Box::new(codex).stop());
}

#[test]
fn pre_fork_reply_access_violation_awaits_fork_reply_then_checks_and_archives() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.limited = Some(review::Limited::new(crate::harness::LimitedSession {
        system_copy: false,
        collaborate: false,
        delegates: false,
        access: crowbar_protocol::lever::DelegateAccess::Commands,
        cwd: "/tmp".into(),
        model: "fixture".into(),
        effort: "high".into(),
    }));
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
    });
    let open_id = codex.call("thread/fork", json!({}), Pending::Open);

    codex.receive(Frame {
        id: None,
        method: Some("thread/settings/updated".into()),
        params: json!({"threadId": "fork-early", "threadSettings": {"model": "other", "effort": "high"}}),
        result: Value::Null,
        error: None,
    });
    assert!(codex.protocol.events.is_empty());
    assert!(matches!(
        codex.protocol.discarding_fork.as_ref().map(|d| &d.phase),
        Some(DiscardPhase::AwaitingForkReply { open_id: id }) if *id == open_id
    ));
    assert!(codex.protocol.discard_timeout().is_some());

    codex.receive(Frame {
        id: Some(json!(open_id)),
        method: None,
        params: Value::Null,
        result: json!({
            "thread": {
                "id": "fork-early",
                "cwd": "/tmp",
                "forkedFromId": "source-1",
                "source": "appServer",
                "ephemeral": false,
                "turns": []
            }
        }),
        error: None,
    });
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [Event::CheckForkDiscard { thread_id, session_id }] if thread_id == "t-1" && session_id == "fork-early"
    ));
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-early", true);
    let DiscardPhase::Archiving {
        request_id: archive_id, ..
    } = codex.protocol.discarding_fork.as_ref().unwrap().phase
    else {
        panic!("expected Archiving phase");
    };
    codex.receive(Frame {
        id: Some(json!(archive_id)),
        method: None,
        params: Value::Null,
        result: json!({}),
        error: None,
    });
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. },
            Event::Exited
        ] if message.contains("changed settings before identifying")
    ));

    codex.protocol.events.clear();
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
    });
    let _hang_open_id = codex.call("thread/fork", json!({}), Pending::Open);
    codex.receive(Frame {
        id: None,
        method: Some("thread/started".into()),
        params: json!({"thread": {"id": "helper-1", "parentThreadId": "fork-hang"}}),
        result: Value::Null,
        error: None,
    });
    assert!(codex.protocol.events.is_empty());
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(codex.protocol.fork.is_none());
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::UnknownUpdate { plain_text, .. },
            Event::SessionFailed { turn: 2, failure: crate::harness::Failure { message, .. }, .. },
            Event::Exited
        ] if plain_text.contains("in time") && message.contains("started a helper")
    ));

    finish_departing(Box::new(codex).stop());
}

#[test]
fn deferred_approval_timeout_fails_promptly_and_archives_in_background_when_approved() {
    let dir = TempDir::new("deferred");

    let approved_out = dir.join("approved.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&approved_out));
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-deferred".into(),
        "original fork failure".into(),
        AfterDiscard::Fail,
    );
    codex.protocol.events.clear();

    codex.finish_fork_discard(DiscardEnd::TimedOut);
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(codex.next_timeout().is_none());
    assert!(!codex.protocol.discard_timed_out());
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. }] if message == "original fork failure"
    ));
    codex.protocol.events.clear();
    assert!(!codex.has_pending_events());
    assert_eq!(codex.pending_fork_discard(), Some("fork-deferred"));
    assert!(codex.own_session_ids().contains(&"fork-deferred".to_string()));

    codex.resolve_fork_discard("fork-deferred", true);
    assert!(codex.pending_fork_discard().is_none());
    assert!(codex.own_session_ids().contains(&"fork-deferred".to_string()));
    assert!(codex.protocol.fork_archive_unflushed);
    flush_writes(&mut codex);
    assert!(!codex.protocol.fork_archive_unflushed);
    let bg_id = *codex.protocol.background_archives.keys().next().unwrap();

    codex.protocol.turn = Some(2);
    codex.protocol.work = Some(Work::Send {
        message: "next".into(),
        input: json!([]),
    });
    codex.receive(Frame {
        id: Some(json!(bg_id)),
        method: None,
        params: Value::Null,
        result: Value::Null,
        error: Some(json!({"code": -32603, "message": "bg error"})),
    });
    assert!(codex.protocol.events.is_empty());
    assert_eq!(codex.protocol.turn, Some(2));
    assert!(codex.protocol.work.is_some());
    assert!(codex.own_session_ids().contains(&"fork-deferred".to_string()));
    assert_eq!(codex.take_abandoned_fork_archives(), vec!["fork-deferred".to_string()]);
    assert!(!codex.own_session_ids().contains(&"fork-deferred".to_string()));

    finish_departing(Box::new(codex).stop());
    let lines: Vec<Value> = std::fs::read_to_string(&approved_out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["method"], "thread/archive");
    assert_eq!(lines[0]["params"]["threadId"], "fork-deferred");

    let refused_out = dir.join("refused.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&refused_out));
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-refused".into(),
        "original fork failure".into(),
        AfterDiscard::Fail,
    );
    codex.protocol.events.clear();
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    codex.protocol.events.clear();
    assert_eq!(codex.pending_fork_discard(), Some("fork-refused"));
    codex.resolve_fork_discard("fork-refused", false);
    assert!(codex.pending_fork_discard().is_none());
    assert!(!codex.own_session_ids().contains(&"fork-refused".to_string()));
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&refused_out).unwrap().is_empty());

    let access_out = dir.join("access.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&access_out));
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-access".into(),
        "access violated".into(),
        AfterDiscard::StopForAccess,
    );
    codex.protocol.events.clear();
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    assert_eq!(codex.pending_fork_discard(), Some("fork-access"));
    assert!(codex.own_session_ids().contains(&"fork-access".to_string()));
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::AccessChanged { .. },
            Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. },
            Event::Exited
        ] if message == "access violated"
    ));
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&access_out).unwrap().is_empty());
}

#[test]
fn resolve_fork_discard_preserves_original_discard_deadline() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard("fork-deadline-1".into(), "failed".into(), AfterDiscard::Fail);
    let expected_1 = Instant::now() + Duration::from_secs(60);
    codex.protocol.discarding_fork.as_mut().unwrap().deadline = expected_1;
    codex.resolve_fork_discard("fork-deadline-1", true);
    let discard_1 = codex.protocol.discarding_fork.as_ref().unwrap();
    assert!(matches!(discard_1.phase, DiscardPhase::Archiving { .. }));
    assert_eq!(discard_1.deadline, expected_1);
    codex.protocol.clear_discard();

    codex.protocol.limited = Some(review::Limited::new(crate::harness::LimitedSession {
        system_copy: false,
        collaborate: false,
        delegates: false,
        access: crowbar_protocol::lever::DelegateAccess::Commands,
        cwd: "/tmp".into(),
        model: "fixture".into(),
        effort: "high".into(),
    }));
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
    });
    let open_id = codex.call("thread/fork", json!({}), Pending::Open);
    codex.await_fork_reply_for_discard(open_id, "access violated".into());
    let expected_2 = Instant::now() + Duration::from_secs(50);
    codex.protocol.discarding_fork.as_mut().unwrap().deadline = expected_2;
    codex.receive(Frame {
        id: Some(json!(open_id)),
        method: None,
        params: Value::Null,
        result: json!({
            "thread": {
                "id": "fork-deadline-2",
                "cwd": "/tmp",
                "forkedFromId": "source-1",
                "source": "appServer",
                "ephemeral": false,
                "turns": []
            }
        }),
        error: None,
    });
    let discard_2 = codex.protocol.discarding_fork.as_ref().unwrap();
    assert!(matches!(
        discard_2.phase,
        DiscardPhase::AwaitingApproval { ref session_id } if session_id == "fork-deadline-2"
    ));
    assert_eq!(discard_2.deadline, expected_2);
    codex.resolve_fork_discard("fork-deadline-2", true);
    let discard_2 = codex.protocol.discarding_fork.as_ref().unwrap();
    assert!(matches!(discard_2.phase, DiscardPhase::Archiving { .. }));
    assert_eq!(discard_2.deadline, expected_2);
    finish_departing(Box::new(codex).stop());
}

#[test]
fn archive_orphan_session_queues_background_archive_only_when_initialized_and_idle() {
    let dir = TempDir::new("orphan-archive");
    let out = dir.join("out.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&out));
    codex.protocol.initialized = false;
    assert!(!codex.archive_orphan_session("orphan-before-init"));
    assert!(codex.protocol.background_archives.is_empty());

    codex.protocol.initialized = true;
    codex.request_fork_discard("fork-active".into(), "failed".into(), AfterDiscard::Fail);
    assert!(!codex.archive_orphan_session("orphan-during-discard"));
    codex.protocol.clear_discard();

    codex.protocol.work = Some(Work::History);
    assert!(!codex.archive_orphan_session("orphan-during-work"));
    assert!(codex.protocol.background_archives.is_empty());
    codex.protocol.work = None;

    codex.protocol.turn = Some(1);
    assert!(!codex.archive_orphan_session("orphan-during-turn"));
    assert!(codex.protocol.background_archives.is_empty());
    codex.protocol.turn = None;

    codex.protocol.turn_id = Some("turn-1".into());
    assert!(!codex.archive_orphan_session("orphan-during-turn-id"));
    assert!(codex.protocol.background_archives.is_empty());
    codex.protocol.turn_id = None;

    let helper = crate::codex::HelperTurn::new("turn-1", None);
    codex.protocol.child_turns.insert("child-1".into(), helper);
    assert!(!codex.archive_orphan_session("orphan-during-child-turn"));
    assert!(codex.protocol.background_archives.is_empty());
    codex.protocol.child_turns.clear();

    assert!(codex.archive_orphan_session("orphan-1"));
    assert!(codex.has_background_archive());
    assert!(!codex.archive_orphan_session("orphan-while-background-in-flight"));
    assert_eq!(codex.protocol.background_archives.len(), 1);
    assert!(!codex.protocol.fork_archive_unflushed);
    assert!(codex.own_session_ids().contains(&"orphan-1".to_string()));
    let bg_id = *codex.protocol.background_archives.keys().next().unwrap();
    codex.protocol.turn = Some(1);
    codex.protocol.work = Some(Work::Send {
        message: "hello".into(),
        input: json!([]),
    });
    codex.receive(Frame {
        id: Some(json!(bg_id)),
        method: None,
        params: Value::Null,
        result: json!({}),
        error: None,
    });
    assert!(!codex.has_background_archive());
    assert!(!codex.own_session_ids().contains(&"orphan-1".to_string()));
    assert_eq!(codex.protocol.turn, Some(1));
    assert!(codex.protocol.work.is_some());

    codex.protocol.turn = None;
    codex.protocol.work = None;
    codex.push_exited();
    assert!(!codex.archive_orphan_session("orphan-after-exit"));

    finish_departing(Box::new(codex).stop());
    let lines: Vec<Value> = std::fs::read_to_string(&out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["method"], "thread/archive");
    assert_eq!(lines[0]["params"]["threadId"], "orphan-1");
}

fn backpressured_codex(script: &str, args: &[&std::path::Path]) -> (Codex, usize) {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("sh");
    cmd.args(["-c", script, "_"]);
    for arg in args {
        cmd.arg(arg);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let filler = [b'\n'; 4096];
    let mut written = 0usize;
    {
        let stdin = child.stdin.as_mut().unwrap();
        crate::sys::set_nonblocking(stdin.as_raw_fd()).unwrap();
        loop {
            match stdin.write(&filler) {
                Ok(0) => break,
                Ok(n) => written += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => panic!("failed to fill stdin pipe: {e}"),
            }
        }
    }
    assert!(written > 0, "expected kernel pipe buffer to accept filler bytes");
    let process = HarnessProcess::from_child("test", child).ok().unwrap();
    (
        Codex {
            process,
            in_cgroup: false,
            unsaved: false,
            protocol: Protocol {
                initialized: true,
                thread: "t-1".into(),
                cwd: "/tmp".into(),
                ..Default::default()
            },
        },
        written,
    )
}

#[test]
fn stop_never_flushes_unrelated_turn_start_when_mixed_with_orphan_archive() {
    let dir = TempDir::new("mixed-buffer");

    let out_before = dir.join("before.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&out_before));
    codex.call("turn/start", json!({"threadId": "main"}), Pending::Turn(1));
    assert!(codex.wants_write());
    assert!(codex.protocol.non_archive_unflushed);
    assert!(!codex.archive_orphan_session("orphan-blocked"));
    assert!(codex.protocol.background_archives.is_empty());
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&out_before).unwrap().is_empty());

    let out_candidate = dir.join("candidate.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&out_candidate));
    codex.call("turn/start", json!({"threadId": "main"}), Pending::Turn(1));
    codex.protocol.fork_candidate = Some("fork-cand".into());
    codex.resolve_fork_discard("fork-cand", true);
    assert!(!codex.protocol.fork_archive_unflushed);
    assert!(codex.protocol.non_archive_unflushed);
    codex.prepare_stop();
    assert_eq!(codex.pending_fork_discards_on_stop(), vec!["fork-cand".to_string()]);
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&out_candidate).unwrap().is_empty());

    let release = dir.join("release");
    let out_after = dir.join("after.jsonl");
    let (mut codex, filler_len) = backpressured_codex(
        r#"while [ ! -f "$1" ]; do sleep 0.01; done; cat > "$2""#,
        &[&release, &out_after],
    );
    assert!(codex.archive_orphan_session("orphan-mixed"));
    assert!(codex.wants_write());
    assert!(codex.protocol.fork_archive_unflushed);
    assert!(!codex.protocol.non_archive_unflushed);
    codex.call("turn/start", json!({"threadId": "main"}), Pending::Turn(1));
    assert!(codex.protocol.non_archive_unflushed);

    std::fs::write(&release, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !std::fs::metadata(&out_after).is_ok_and(|meta| meta.len() >= filler_len as u64) {
        assert!(Instant::now() < deadline, "child never drained filler bytes");
        std::thread::sleep(Duration::from_millis(5));
    }

    finish_departing(Box::new(codex).stop());
    let non_empty: Vec<String> = std::fs::read_to_string(&out_after)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect();
    assert!(non_empty.is_empty(), "stop flushed mixed write buffer: {non_empty:?}");
}

#[test]
fn resolve_fork_discard_on_expired_deadline_uses_background_or_deferred_archive() {
    let dir = TempDir::new("expired-resolve");
    let past = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .unwrap_or_else(Instant::now);

    let bg_out = dir.join("bg.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&bg_out));
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-late-bg".into(),
        "original fork failure".into(),
        AfterDiscard::Fail,
    );
    codex.protocol.events.clear();
    codex.protocol.discarding_fork.as_mut().unwrap().deadline = past;
    codex.resolve_fork_discard("fork-late-bg", true);
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(codex.protocol.fork_archive_unflushed);
    assert!(codex.own_session_ids().contains(&"fork-late-bg".to_string()));
    assert_eq!(codex.protocol.background_archives.len(), 1);
    let bg_id = *codex.protocol.background_archives.keys().next().unwrap();
    assert!(matches!(
        codex.protocol.pending.get(&bg_id),
        Some(Pending::BackgroundDiscard)
    ));
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. }] if message == "original fork failure"
    ));
    finish_departing(Box::new(codex).stop());
    let lines: Vec<Value> = std::fs::read_to_string(&bg_out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["method"], "thread/archive");
    assert_eq!(lines[0]["params"]["threadId"], "fork-late-bg");

    let access_out = dir.join("access.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&access_out));
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-late-access".into(),
        "access violated".into(),
        AfterDiscard::StopForAccess,
    );
    codex.protocol.events.clear();
    codex.protocol.discarding_fork.as_mut().unwrap().deadline = past;
    codex.resolve_fork_discard("fork-late-access", true);
    assert!(codex.protocol.discarding_fork.is_none());
    assert_eq!(codex.pending_fork_discard(), Some("fork-late-access"));
    assert!(codex.own_session_ids().contains(&"fork-late-access".to_string()));
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::AccessChanged { .. },
            Event::SessionFailed { turn: 2, failure: crate::harness::Failure { message, .. }, .. },
            Event::Exited
        ] if message == "access violated"
    ));
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&access_out).unwrap().is_empty());
}

#[test]
fn timed_out_unflushed_archiving_preserves_archive_without_dropping_or_killing() {
    let dir = TempDir::new("unflushed-timeout");

    let bg_out = dir.join("bg.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&bg_out));
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-unflushed-bg".into(),
        "original fork failure".into(),
        AfterDiscard::Fail,
    );
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-unflushed-bg", true);
    assert!(codex.protocol.fork_archive_unflushed);
    let DiscardPhase::Archiving { request_id, .. } = codex.protocol.discarding_fork.as_ref().unwrap().phase else {
        panic!("expected Archiving phase");
    };
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(matches!(
        codex.protocol.pending.get(&request_id),
        Some(Pending::BackgroundDiscard)
    ));
    assert_eq!(
        codex
            .protocol
            .background_archives
            .get(&request_id)
            .map(|archive| archive.session_id.as_str()),
        Some("fork-unflushed-bg")
    );
    assert!(codex.own_session_ids().contains(&"fork-unflushed-bg".to_string()));
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. }] if message == "original fork failure"
    ));
    finish_departing(Box::new(codex).stop());
    let lines: Vec<Value> = std::fs::read_to_string(&bg_out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["method"], "thread/archive");
    assert_eq!(lines[0]["params"]["threadId"], "fork-unflushed-bg");

    let access_out = dir.join("access.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&access_out));
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-unflushed-access".into(),
        "access violated".into(),
        AfterDiscard::StopForAccess,
    );
    codex.protocol.events.clear();
    codex.resolve_fork_discard("fork-unflushed-access", true);
    assert!(codex.protocol.fork_archive_unflushed);
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    assert!(codex.protocol.discarding_fork.is_none());
    assert_eq!(codex.pending_fork_discard(), Some("fork-unflushed-access"));
    assert!(codex.own_session_ids().contains(&"fork-unflushed-access".to_string()));
    assert!(matches!(
        codex.protocol.events.as_slice(),
        [
            Event::AccessChanged { .. },
            Event::SessionFailed { turn: 2, failure: crate::harness::Failure { message, .. }, .. },
            Event::Exited
        ] if message == "access violated"
    ));
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn background_archive_deadline_expires_and_exits_stalled_harness() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.initialized = true;
    assert!(codex.archive_orphan_session("orphan-stalled"));
    assert!(codex.has_background_archive());
    assert!(codex.next_timeout().is_some());
    assert!(!codex.has_pending_events());

    let bg_id = *codex.protocol.background_archives.keys().next().unwrap();
    codex.protocol.background_archives.get_mut(&bg_id).unwrap().deadline = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .unwrap_or_else(Instant::now);

    assert_eq!(codex.next_timeout(), Some(Duration::ZERO));
    assert!(codex.has_pending_events());

    let events = codex.on_readable();
    assert!(matches!(events.as_slice(), [Event::Exited]));
    assert!(!codex.has_background_archive());
    assert!(!codex.protocol.pending.contains_key(&bg_id));
    assert_eq!(codex.pending_fork_discards(), vec!["orphan-stalled".to_string()]);
    assert!(codex.own_session_ids().contains(&"orphan-stalled".to_string()));

    Box::new(codex).kill_tree(&[]);
}

#[test]
fn exited_fork_discard_preserves_unarchived_session_id_for_deferred_archival() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard("fork-awaiting-exit".into(), "original error".into(), AfterDiscard::Fail);
    codex.protocol.events.clear();
    codex.finish_fork_discard(DiscardEnd::Exited);
    assert!(codex.protocol.discarding_fork.is_none());
    assert_eq!(codex.pending_fork_discards(), vec!["fork-awaiting-exit".to_string()]);
    assert!(codex.own_session_ids().contains(&"fork-awaiting-exit".to_string()));
    Box::new(codex).kill_tree(&[]);

    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard(
        "fork-archiving-exit".into(),
        "original error".into(),
        AfterDiscard::Fail,
    );
    codex.resolve_fork_discard("fork-archiving-exit", true);
    codex.protocol.events.clear();
    codex.finish_fork_discard(DiscardEnd::Exited);
    assert!(codex.protocol.discarding_fork.is_none());
    assert_eq!(codex.pending_fork_discards(), vec!["fork-archiving-exit".to_string()]);
    assert!(codex.own_session_ids().contains(&"fork-archiving-exit".to_string()));
    codex.clear_deferred_fork_discards();
    assert!(codex.pending_fork_discards().is_empty());
    assert!(!codex.own_session_ids().contains(&"fork-archiving-exit".to_string()));
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn resolve_fork_discard_refuses_background_archive_while_busy() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.deferred_archive = Some("fork-deferred-busy".into());
    codex.protocol.turn = Some(1);
    codex.resolve_fork_discard("fork-deferred-busy", true);
    assert!(!codex.has_background_archive());
    assert_eq!(codex.pending_fork_discard(), Some("fork-deferred-busy"));

    codex.protocol.turn = None;
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    codex.resolve_fork_discard("fork-deferred-busy", true);
    assert!(!codex.has_background_archive());
    assert_eq!(codex.pending_fork_discard(), Some("fork-deferred-busy"));

    codex.protocol.work = None;
    codex.resolve_fork_discard("fork-deferred-busy", true);
    assert!(codex.has_background_archive());
    assert!(codex.pending_fork_discard().is_none());
    assert_eq!(codex.pending_fork_discards(), vec!["fork-deferred-busy".to_string()]);
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn prepare_stop_preserves_unflushed_mixed_epipe_and_wouldblock_fork_archives() {
    let dir = TempDir::new("stop-preserve");

    let out_cand = dir.join("cand.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&out_cand));
    codex.call(
        "thread/goal/get",
        json!({"threadId": "fork-cand"}),
        Pending::ForkGoal(Box::new(json!({}))),
    );
    codex.protocol.fork_candidate = Some("fork-cand".into());
    codex.resolve_fork_discard("fork-cand", true);
    codex.prepare_stop();
    assert_eq!(codex.pending_fork_discards_on_stop(), vec!["fork-cand".to_string()]);
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&out_cand).unwrap().is_empty());

    let out_await = dir.join("await.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&out_await));
    codex.call("turn/start", json!({"threadId": "main"}), Pending::Turn(1));
    codex.request_fork_discard("fork-await".into(), "failed".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-await", true);
    codex.prepare_stop();
    assert!(codex.protocol.fork_archive_unflushed);
    assert_eq!(codex.pending_fork_discards_on_stop(), vec!["fork-await".to_string()]);
    finish_departing(Box::new(codex).stop());
    assert!(std::fs::read_to_string(&out_await).unwrap().is_empty());

    let out_ok = dir.join("ok.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&out_ok));
    codex.request_fork_discard("fork-flushed".into(), "failed".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-flushed", true);
    codex.prepare_stop();
    assert!(!codex.protocol.fork_archive_unflushed);
    assert!(codex.pending_fork_discards_on_stop().is_empty());
    finish_departing(Box::new(codex).stop());
    let lines: Vec<Value> = std::fs::read_to_string(&out_ok)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["params"]["threadId"], "fork-flushed");

    let mut codex = codex_with_closed_stdin();
    codex.protocol.fork_candidate = Some("fork-epipe".into());
    codex.resolve_fork_discard("fork-epipe", true);
    assert!(codex.protocol.fork_archive_unflushed);
    codex.prepare_stop();
    assert!(codex.protocol.fork_archive_unflushed);
    assert_eq!(codex.pending_fork_discards_on_stop(), vec!["fork-epipe".to_string()]);
    Box::new(codex).kill_tree(&[]);

    let wb_release = dir.join("wb-release");
    let wb_out = dir.join("wb.jsonl");
    let (mut codex, _) = backpressured_codex(
        r#"while [ ! -f "$1" ]; do sleep 0.01; done; cat > "$2""#,
        &[&wb_release, &wb_out],
    );
    codex.request_fork_discard("fork-wouldblock".into(), "failed".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-wouldblock", true);
    assert!(codex.protocol.fork_archive_unflushed);
    assert!(!codex.protocol.non_archive_unflushed);
    codex.prepare_stop();
    assert!(codex.protocol.fork_archive_unflushed);
    assert_eq!(
        codex.pending_fork_discards_on_stop(),
        vec!["fork-wouldblock".to_string()]
    );
    std::fs::write(&wb_release, "").unwrap();
    finish_departing(Box::new(codex).stop());
}

#[test]
fn flushed_timeout_discard_failed_and_background_error_preserve_orphan_ids() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.work = Some(Work::Open {
        turn: 1,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard("fork-flushed-timeout".into(), "original".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-flushed-timeout", true);
    flush_writes(&mut codex);
    assert!(!codex.protocol.fork_archive_unflushed);
    codex.protocol.events.clear();
    codex.finish_fork_discard(DiscardEnd::TimedOut);
    assert!(codex.protocol.discarding_fork.is_none());
    assert_eq!(codex.pending_fork_discards(), vec!["fork-flushed-timeout".to_string()]);
    assert_eq!(
        codex.take_abandoned_fork_archives(),
        vec!["fork-flushed-timeout".to_string()]
    );
    assert!(codex.pending_fork_discards().is_empty());
    Box::new(codex).kill_tree(&[]);

    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    codex.request_fork_discard("fork-rpc-failed".into(), "original".into(), AfterDiscard::Fail);
    codex.resolve_fork_discard("fork-rpc-failed", true);
    flush_writes(&mut codex);
    let DiscardPhase::Archiving { request_id, .. } = codex.protocol.discarding_fork.as_ref().unwrap().phase else {
        panic!("expected Archiving phase");
    };
    codex.protocol.events.clear();
    codex.receive(Frame {
        id: Some(json!(request_id)),
        method: None,
        params: Value::Null,
        result: Value::Null,
        error: Some(json!({"code": -32603, "message": "archive failed"})),
    });
    assert!(codex.protocol.discarding_fork.is_none());
    assert!(!codex.protocol.exited);
    assert_eq!(
        codex.take_abandoned_fork_archives(),
        vec!["fork-rpc-failed".to_string()]
    );
    Box::new(codex).kill_tree(&[]);

    let mut codex = test_codex("cat >/dev/null", None);
    assert!(codex.archive_orphan_session("orphan-bg-err"));
    let err_id = *codex.protocol.background_archives.keys().next().unwrap();
    codex.receive(Frame {
        id: Some(json!(err_id)),
        method: None,
        params: Value::Null,
        result: Value::Null,
        error: Some(json!({"code": -32603, "message": "transient"})),
    });
    assert!(!codex.has_background_archive());
    assert!(codex.protocol.events.is_empty());
    assert_eq!(codex.take_abandoned_fork_archives(), vec!["orphan-bg-err".to_string()]);

    assert!(codex.archive_orphan_session("orphan-bg-ok"));
    let ok_id = *codex.protocol.background_archives.keys().next().unwrap();
    codex.receive(Frame {
        id: Some(json!(ok_id)),
        method: None,
        params: Value::Null,
        result: json!({}),
        error: None,
    });
    assert!(!codex.has_background_archive());
    assert!(codex.take_abandoned_fork_archives().is_empty());
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn forget_session_preserves_background_and_abandoned_fork_archives() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.session = Some("main-session".into());
    assert!(codex.archive_orphan_session("orphan-bg-keep"));
    let bg_id = *codex.protocol.background_archives.keys().next().unwrap();
    codex
        .protocol
        .push_abandoned_fork_archive("orphan-abandoned-keep".into());

    codex.forget_session("t-1");
    assert!(codex.protocol.session.is_none());
    assert!(codex.has_background_archive());
    assert!(codex.protocol.pending.contains_key(&bg_id));
    assert!(codex.own_session_ids().contains(&"orphan-bg-keep".to_string()));
    assert!(codex.own_session_ids().contains(&"orphan-abandoned-keep".to_string()));

    codex.receive(Frame {
        id: Some(json!(bg_id)),
        method: None,
        params: Value::Null,
        result: json!({}),
        error: None,
    });
    assert!(!codex.has_background_archive());
    assert_eq!(
        codex.take_abandoned_fork_archives(),
        vec!["orphan-abandoned-keep".to_string()]
    );
    Box::new(codex).kill_tree(&[]);
}

#[test]
fn a_held_session_lists_its_tools_again_only_for_its_own_bridge_and_fails_when_nothing_is_said() {
    let held = || {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.limited = Some(review::Limited::new(crate::harness::LimitedSession {
            system_copy: false,
            collaborate: true,
            delegates: false,
            access: crowbar_protocol::lever::DelegateAccess::Commands,
            cwd: "/tmp".into(),
            model: "fixture".into(),
            effort: "high".into(),
        }));
        codex.protocol.work = Some(Work::Open {
            turn: 1,
            servers: Vec::new(),
            recovered: false,
        });
        codex.protocol.loading = Some("mine".into());
        codex.list_limited_tools(Box::new(json!({"thread":{"id":"mine"}})));
        let id = *codex.protocol.pending.keys().next().unwrap();
        codex.receive(Frame {
            id: Some(json!(id)),
            method: None,
            params: Value::Null,
            result: json!({"nextCursor":null,"data":[{"name":"crowbar","runtimeStatus":"starting",
                "tools":{},"resources":[],"resourceTemplates":[]}]}),
            error: None,
        });
        assert!(codex.protocol.pending.is_empty());
        assert!(codex.protocol.events.is_empty());
        codex
    };
    let told = |codex: &mut Codex, thread: &str, name: &str, status: &str| {
        let params = json!({"threadId":thread,"name":name,"status":status});
        codex.notification("mcpServer/startupStatus/updated", &params);
        codex.protocol.pending.len()
    };

    let mut codex = held();
    assert_eq!(told(&mut codex, "other", "crowbar", "ready"), 0);
    assert_eq!(told(&mut codex, "mine", "example", "ready"), 0);
    assert_eq!(told(&mut codex, "mine", "crowbar", "starting"), 0);
    assert_eq!(told(&mut codex, "mine", "crowbar", "unknown"), 0);
    assert_eq!(told(&mut codex, "mine", "crowbar", "ready"), 1);
    assert_eq!(told(&mut codex, "mine", "crowbar", "ready"), 1);
    finish_departing(Box::new(codex).stop());

    let mut codex = held();
    codex.forget_session("t-1");
    codex.protocol.loading = Some("mine".into());
    codex.protocol.work = Some(Work::Open {
        turn: 2,
        servers: Vec::new(),
        recovered: false,
    });
    assert_eq!(told(&mut codex, "mine", "crowbar", "ready"), 0);
    finish_departing(Box::new(codex).stop());

    let mut codex = held();
    assert!(codex.next_timeout().is_some_and(|left| left > Duration::from_secs(30)));
    assert!(!codex.has_pending_events());
    codex.protocol.bridge_start.expire();
    assert!(codex.has_pending_events());
    assert!(matches!(
        codex.on_readable().as_slice(),
        [Event::SessionFailed { turn: 1, failure: crate::harness::Failure { message, .. }, .. }] if message == crate::harness::task_failure::TASK_TOOLS
    ));
    assert_eq!(codex.next_timeout(), None);
    finish_departing(Box::new(codex).stop());

    let mut codex = held();
    codex.protocol.fail("Another reason.");
    assert_eq!(codex.next_timeout(), None);
    finish_departing(Box::new(codex).stop());
}

fn seen(path: Option<&str>, data: Option<&str>) -> ViewedImage {
    ViewedImage {
        path: path.map(Into::into),
        data_base64: data.map(str::to_owned),
    }
}

fn pictures(p: &mut Protocol, child: bool, item: Value) -> Vec<ViewedImage> {
    p.events.clear();
    let sid = if child { "child" } else { "main" };
    p.item(sid, child, &item, true);
    match p.events.as_slice() {
        [
            Event::Act { harness_call_id, .. },
            Event::ActImages {
                thread_id,
                harness_subagent_id: None,
                harness_call_id: call,
                images,
            },
        ] if !child && call == harness_call_id && *thread_id == p.thread => images.clone(),
        [
            Event::SubagentAct { harness_call_id, .. },
            Event::ActImages {
                thread_id,
                harness_subagent_id: Some(agent),
                harness_call_id: call,
                images,
            },
        ] if child && agent == "child" && call == harness_call_id && *thread_id == p.thread => images.clone(),
        [Event::Act { .. } | Event::SubagentAct { .. }] => Vec::new(),
        events => panic!("{events:?}"),
    }
}

fn mcp_call(id: &str, server: &str, tool: &str, status: &str) -> Value {
    json!({"type":"mcpToolCall","id":id,"server":server,"environmentId":null,"tool":tool,"status":status,
        "arguments":{},"appContext":null,"mcpAppUi":null,"pluginId":null,"readOnlyHint":null,
        "result":{"content":[{"type":"text","text":"here"},{"type":"image","data":"bytes","mimeType":"image/png"}],
            "structuredContent":null,"_meta":null},"error":null,"durationMs":3})
}

#[test]
fn an_image_codex_opened_is_reported_with_its_path_when_the_view_is_done() {
    for child in [false, true] {
        let mut p = Protocol {
            thread: "t-1".into(),
            cwd: "/work".into(),
            ..Default::default()
        };
        let view = |path: &str| json!({"type":"imageView","id":path,"path":path});
        let sid = if child { "child" } else { "main" };
        p.item(sid, child, &view("/shots/a.png"), false);
        assert_eq!(p.events.len(), 1);
        assert_eq!(
            pictures(&mut p, child, view("/shots/a.png")),
            [seen(Some("/shots/a.png"), None)]
        );
        p.events.clear();
        p.item(sid, child, &view("/shots/a.png"), true);
        assert!(p.events.is_empty());
        assert_eq!(
            pictures(&mut p, child, view("b.png")),
            [seen(Some("/work/b.png"), None)]
        );
        p.cwd.clear();
        assert_eq!(pictures(&mut p, child, view("c.png")), []);
    }
}

#[test]
fn a_tool_on_another_server_reports_its_pictures_and_levers_own_never_do() {
    let mut p = Protocol::default();
    for child in [false, true] {
        for tool in ["snap", "capture", "zoom", "click", "capture_window", "read_clipboard"] {
            assert_eq!(
                pictures(
                    &mut p,
                    child,
                    mcp_call(&format!("pics-{tool}"), "pics", tool, "completed")
                ),
                [seen(None, Some("bytes"))]
            );
            assert_eq!(
                pictures(
                    &mut p,
                    child,
                    mcp_call(&format!("own-{tool}"), "crowbar", tool, "completed")
                ),
                []
            );
        }
    }
    assert_eq!(
        pictures(&mut p, false, mcp_call("failed", "pics", "snap", "failed")),
        []
    );
    for server in ["", " ", " crowbar "] {
        let nobodys = mcp_call(&format!("server-{server}"), server, "snap", "completed");
        assert_eq!(pictures(&mut p, false, nobodys), [], "{server:?}");
    }
    let mut unnamed = mcp_call("unnamed", "", "snap", "completed");
    unnamed.as_object_mut().unwrap().remove("server");
    assert_eq!(pictures(&mut p, false, unnamed), []);
    let mut long = mcp_call("long", "pics", "snap", "completed");
    long["result"]["content"] = json!([{"type":"text","text":"{\"content\":[{\"type\":\"image\",\"data\":\"iVBO"}]);
    assert_eq!(pictures(&mut p, false, long), []);
}

#[test]
fn a_dynamic_tool_reports_only_the_pictures_it_returned_inline() {
    let mut p = Protocol::default();
    let call = |id: &str, success: bool| {
        json!({"type":"dynamicToolCall","id":id,"namespace":null,"tool":"look","arguments":{},"status":"completed",
        "success":success,"durationMs":1,"contentItems":[
            {"type":"inputText","text":"data:image/png;base64,text"},
            {"type":"inputImage","imageUrl":"https://example.org/a.png"},
            {"type":"inputImage","imageUrl":"file:///a.png"},
            {"type":"inputImage","imageUrl":"data:image/png,plain"},
            {"type":"inputImage","imageUrl":"data:image/png;base64,"},
            {"type":"inputImage","imageUrl":"data:image/png;base64,first"},
            {"type":"inputAudio","audioUrl":"data:audio/wav;base64,sound"},
            {"type":"inputImage","imageUrl":"data:application/octet-stream;base64,second"}
        ]})
    };
    assert_eq!(
        pictures(&mut p, false, call("one", true)),
        [seen(None, Some("first")), seen(None, Some("second"))]
    );
    assert_eq!(pictures(&mut p, false, call("two", false)), []);
}

#[test]
fn a_codex_call_reports_at_most_the_pictures_an_act_can_hold() {
    let mut p = Protocol::default();
    for count in [0, 1, MAX_IMAGES_IN_ACT, MAX_IMAGES_IN_ACT + 1] {
        let mut call = mcp_call(&count.to_string(), "pics", "snap", "completed");
        call["result"]["content"] = (0..count)
            .map(|n| json!({"type":"image","data":format!("p{n}"),"mimeType":"image/png"}))
            .collect();
        let said = pictures(&mut p, false, call);
        assert_eq!(said.len(), count.min(MAX_IMAGES_IN_ACT));
        assert!(
            said.iter()
                .enumerate()
                .all(|(n, picture)| *picture == seen(None, Some(&format!("p{n}"))))
        );
    }
}

#[test]
fn an_image_codex_generated_is_not_one_it_viewed() {
    let mut p = Protocol::default();
    p.item(
        "main",
        false,
        &json!({"type":"imageGeneration","id":"g","status":"completed","result":"bytes","savedPath":"/work/a.png"}),
        true,
    );
    assert!(p.events.is_empty());
}

#[test]
fn only_a_helpers_own_turn_says_that_it_works_and_how_it_ended() {
    let statuses = [
        (None, None),
        (Some("pendingInit"), None),
        (Some("running"), None),
        (Some("completed"), Some("done")),
        (Some("errored"), Some("failed")),
        (Some("notFound"), Some("failed")),
        (Some("interrupted"), Some("stopped")),
        (Some("shutdown"), Some("stopped")),
    ];
    for (status, ending) in statuses {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.session = Some("main".into());
        codex.protocol.turn = Some(1);
        codex.protocol.turn_id = Some("turn".into());
        let states = |codex: &mut Codex| -> Vec<Option<String>> {
            let updated = |event| match event {
                Event::SubagentUpdated { state, .. } => Some(state),
                _ => None,
            };
            codex.protocol.events.drain(..).filter_map(updated).collect()
        };
        let named = |codex: &mut Codex, id: &str, helper: &str| {
            let agents = status.map_or(json!({}), |status| json!({helper:{"status":status}}));
            let item = json!({"type":"collabAgentToolCall","id":id,"receiverThreadIds":[helper],"agentsStates":agents});
            codex.notification("item/started", &json!({"threadId":"main","turnId":"turn","item":item}));
        };
        let ending = ending.map(str::to_owned);
        let working = Some("working".to_owned());

        named(&mut codex, "1", "unheard");
        assert_eq!(
            states(&mut codex),
            Vec::from_iter(ending.clone().map(Some)),
            "{status:?}"
        );

        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"work"}}));
        named(&mut codex, "2", "helper");
        assert_eq!(states(&mut codex), [ending.or(working.clone())], "{status:?}");

        let ended = json!({"threadId":"helper","turn":{"id":"work","status":"failed","error":{"message":"No"}}});
        codex.notification("turn/completed", &ended);
        assert_eq!(states(&mut codex), [Some("failed".to_owned())], "{status:?}");
        named(&mut codex, "3", "helper");
        let again = json!({"thread":{"id":"helper","parentThreadId":"main"}});
        codex.notification("thread/started", &again);
        assert_eq!(states(&mut codex), [None::<String>; 0], "{status:?}");

        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"more"}}));
        assert_eq!(states(&mut codex), [working], "{status:?}");
    }
}

#[test]
fn goal_shutdown_a_request_from_an_early_helper_stays_with_its_launcher() {
    for (restart, withdrawn) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.session = Some("main".into());
        codex.protocol.turn = Some(1);
        codex.protocol.turn_id = Some("first".into());
        if restart {
            codex.protocol.ended_helpers.insert("helper".into(), Some(1));
        } else {
            codex.notification(
                "thread/started",
                &json!({"thread":{"id":"helper","parentThreadId":"main"}}),
            );
            codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"one"}}));
            codex.notification(
                "turn/completed",
                &json!({"threadId":"helper","turn":{"id":"one","status":"completed"}}),
            );
        }
        codex.protocol.turn = Some(2);
        codex.protocol.turn_id = Some("next".into());
        codex.protocol.events.clear();
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"two"}}));
        codex.request(
            json!("check"),
            "item/commandExecution/requestApproval",
            &json!({"threadId":"helper","turnId":"two","itemId":"cmd","command":"pwd","cwd":"/tmp"}),
        );
        if withdrawn {
            codex.notification("serverRequest/resolved", &json!({"requestId":"check"}));
        }
        let item = json!({"type":"collabAgentToolCall","id":"action","tool":"sendInput","status":"inProgress","senderThreadId":"main","receiverThreadIds":["helper"],"agentsStates":{}});
        codex.notification("item/started", &json!({"threadId":"main","turnId":"next","item":item}));
        let mut launched = None;
        let mut assigned = false;
        let mut requests = 0;
        for event in &codex.protocol.events {
            match event {
                Event::SubagentUpdated {
                    state: Some(state),
                    launch,
                    ..
                } if state == "working" => {
                    launched = launch.and_then(|l| l.pending);
                    assert!(launched.is_some(), "{restart} {withdrawn}");
                }
                Event::SubagentOwner { pending, turn, .. } => {
                    assert_eq!(Some(*pending), launched);
                    assert_eq!(*turn, Some(2));
                    assigned = true;
                }
                Event::PermissionRequested {
                    harness_subagent_id, ..
                } => {
                    assert!(launched.is_some());
                    assert_eq!(harness_subagent_id.as_deref(), Some("helper"));
                    requests += 1;
                }
                _ => {}
            }
        }
        assert!(assigned);
        assert_eq!(requests, 1);
        assert_eq!(codex.protocol.requests.len(), usize::from(!withdrawn));
        assert_eq!(
            codex
                .protocol
                .events
                .iter()
                .filter(|e| matches!(e, Event::PermissionWithdrawn { .. }))
                .count(),
            usize::from(withdrawn)
        );
    }
}

#[test]
fn goal_shutdown_a_completed_nested_run_inherits_its_unconfirmed_parent_even_after_the_prompt() {
    for prompt_ended in [false, true] {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.session = Some("main".into());
        codex.protocol.turn = Some(2);
        codex.protocol.turn_id = Some("second".into());
        codex.remember_subagents("t1", [("reader".into(), None)].into());
        codex.notification("turn/started", &json!({"threadId":"reader","turn":{"id":"read"}}));
        let pending = codex
            .protocol
            .events
            .iter()
            .find_map(|e| match e {
                Event::SubagentUpdated { launch, .. } => launch.and_then(|l| l.pending),
                _ => None,
            })
            .unwrap();
        codex.notification("turn/started", &json!({"threadId":"page","turn":{"id":"look"}}));
        codex.notification(
            "turn/completed",
            &json!({"threadId":"page","turn":{"id":"look","status":"completed"}}),
        );
        if prompt_ended {
            codex.notification(
                "turn/completed",
                &json!({"threadId":"main","turn":{"id":"second","status":"completed"}}),
            );
        }
        codex.protocol.events.clear();
        let report = json!({"thread":{"id":"page","parentThreadId":"reader","agentNickname":"Index"}});
        codex.notification("thread/started", &report);
        codex.notification("thread/started", &report);
        let runs: Vec<_> = codex
            .protocol
            .events
            .iter()
            .filter_map(|e| match e {
                Event::SubagentUpdated {
                    harness_subagent_id,
                    state,
                    launch,
                    ..
                } if harness_subagent_id == "page" => Some((state.as_deref(), launch.and_then(|l| l.pending))),
                _ => None,
            })
            .collect();
        assert_eq!(
            runs,
            [(Some("done"), Some(pending)), (None, None)],
            "prompt ended {prompt_ended}"
        );
    }
}

#[test]
fn goal_shutdown_codex_reports_the_original_launch_before_the_session_takes_another_turn() {
    for named in [false, true] {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.session = Some("main".into());
        codex.protocol.turn = Some(1);
        codex.notification(
            "thread/started",
            &json!({"thread":{"id":"helper","parentThreadId":"main","agentNickname":named.then_some("Index")}}),
        );
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"original"}}));
        codex.notification(
            "turn/completed",
            &json!({"threadId":"helper","turn":{"id":"original","status":"completed"}}),
        );
        codex.protocol.turn = Some(2);
        codex.protocol.turn_id = Some("second".into());
        let item = json!({"type":"collabAgentToolCall","id":"follow","tool":"sendInput","status":"inProgress","senderThreadId":"main","receiverThreadIds":["helper"],"agentsStates":{}});
        codex.notification(
            "item/started",
            &json!({"threadId":"main","turnId":"second","item":item}),
        );
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"again"}}));
        let senders: Vec<_> = codex
            .protocol
            .events
            .iter()
            .filter_map(|e| match e {
                Event::SubagentUpdated { state, launch, .. } if state.as_deref() != Some("done") => {
                    Some(launch.and_then(|l| l.turn))
                }
                _ => None,
            })
            .collect();
        let mut expected = vec![Some(1), Some(2)];
        if named {
            expected.insert(0, Some(1));
        }
        assert_eq!(senders, expected, "{named}");
    }
}

#[test]
fn goal_shutdown_only_an_explicit_codex_launch_assigns_a_new_run() {
    for (tool, status, starts) in [
        ("sendInput", "inProgress", true),
        ("resumeAgent", "completed", true),
        ("followupTask", "completed", true),
        ("sendInput", "failed", false),
        ("resumeAgent", "interrupted", false),
        ("wait", "completed", false),
        ("closeAgent", "completed", false),
        ("interruptAgent", "completed", false),
        ("sendMessage", "completed", false),
    ] {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.session = Some("main".into());
        codex.protocol.turn = Some(1);
        codex.protocol.turn_id = Some("first".into());
        codex.notification(
            "thread/started",
            &json!({"thread":{"id":"helper","parentThreadId":"main"}}),
        );
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"one"}}));
        codex.notification(
            "turn/completed",
            &json!({"threadId":"helper","turn":{"id":"one","status":"completed"}}),
        );
        codex.protocol.turn = Some(2);
        codex.protocol.turn_id = Some("next".into());
        let item = json!({"type":"collabAgentToolCall","id":"action","tool":tool,"status":"inProgress","senderThreadId":"main","receiverThreadIds":["helper"],"agentsStates":{}});
        codex.notification("item/started", &json!({"threadId":"main","turnId":"next","item":item}));
        if status != "inProgress" {
            let mut finish = item.clone();
            finish["status"] = json!(status);
            codex.notification(
                "item/completed",
                &json!({"threadId":"main","turnId":"next","item":finish}),
            );
        }
        codex.protocol.events.clear();
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"two"}}));
        if !starts {
            assert!(
                codex
                    .protocol
                    .events
                    .iter()
                    .any(|event|matches!(event, Event::SubagentUpdated { state:Some(state), launch:Some(launch), .. } if state=="working" && launch.turn==Some(1) && launch.pending.is_some()))
            );
            codex.protocol.finish(TurnOutcome::Done);
        }
        let launch = codex.protocol.events.iter().find_map(|event| match event {
            Event::SubagentUpdated {
                state: Some(state),
                launch,
                ..
            } if state == "working" => {
                Some(launch.is_some_and(|launch| launch.turn == Some(2) && launch.pending.is_none()))
            }
            _ => None,
        });
        assert_eq!(launch, Some(starts), "{tool} {status}");
        codex.notification(
            "turn/completed",
            &json!({"threadId":"helper","turn":{"id":"two","status":"completed"}}),
        );
        if status == "inProgress" {
            let mut finish = item;
            finish["status"] = json!("completed");
            codex.notification(
                "item/completed",
                &json!({"threadId":"main","turnId":"next","item":finish}),
            );
        }
        codex.protocol.events.clear();
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"three"}}));
        assert!(
            !codex
                .protocol
                .events
                .iter()
                .any(|event| matches!(event, Event::SubagentUpdated { launch: Some(launch), .. } if launch.turn==Some(2) && launch.pending.is_none())),
            "{tool} {status}"
        );
    }
}

#[test]
fn a_helper_that_ends_before_codex_names_it_keeps_that_end() {
    let ends = [("completed", "done"), ("interrupted", "stopped"), ("failed", "failed")];
    for ((status, state), named) in ends.into_iter().flat_map(|end| [(end, true), (end, false)]) {
        let mut codex = test_codex("cat >/dev/null", None);
        codex.protocol.session = Some("main".into());
        codex.protocol.turn = Some(1);
        codex.protocol.turn_id = Some("turn".into());
        codex.notification("turn/started", &json!({"threadId":"helper","turn":{"id":"work"}}));
        let ended = json!({"id":"work","status":status,"error":{"message":"No"}});
        codex.notification("turn/completed", &json!({"threadId":"helper","turn":ended}));
        assert!(codex.protocol.events.is_empty());
        if named {
            codex.notification(
                "thread/started",
                &json!({"thread":{"id":"helper","parentThreadId":"main","agentNickname":"Ada"}}),
            );
        } else {
            let item = json!({"type":"collabAgentToolCall","id":"1","receiverThreadIds":["helper"],
                "agentsStates":{"helper":{"status":"pendingInit"}}});
            codex.notification("item/started", &json!({"threadId":"main","turnId":"turn","item":item}));
        }
        let updated = |event| match event {
            Event::SubagentUpdated { state, error, .. } => Some((state, error.is_some())),
            _ => None,
        };
        let told: Vec<_> = codex.protocol.events.drain(..).filter_map(updated).collect();
        assert_eq!(told, [(Some(state.to_owned()), state == "failed")], "{status} {named}");
        assert!(codex.protocol.child_turns.is_empty());
    }
}

#[test]
fn unfinished_commands_on_failed_or_interrupted_turns_do_not_run_on_as_background_work() {
    let dir = TempDir::new("unfinished");
    for (status, stopping) in [
        ("failed", false),
        ("failed", true),
        ("interrupted", false),
        ("interrupted", true),
        ("completed", true),
    ] {
        for helper in [false, true] {
            let capture = dir.join(&format!("{status}-{stopping}-{helper}.jsonl"));
            let mut codex = test_codex(r#"cat > "$1""#, Some(&capture));
            codex.protocol.session = Some("main".into());
            codex.protocol.turn = Some(1);
            codex.protocol.turn_id = Some("turn".into());
            let sid = if helper { "helper" } else { "main" };
            if helper {
                codex.notification(
                    "thread/started",
                    &json!({"thread":{"id":"helper","parentThreadId":"main"}}),
                );
                codex.notification("turn/started", &json!({"threadId":sid,"turn":{"id":"turn"}}));
            }
            let item =
                json!({"type":"commandExecution","id":"cmd","command":"serve","processId":"100","status":"inProgress"});
            codex.notification("item/started", &json!({"threadId":sid,"turnId":"turn","item":item}));
            if stopping {
                codex.cancel_session(sid);
            }
            codex.protocol.events.clear();
            codex.notification(
                "turn/completed",
                &json!({"threadId":sid,"turn":{"id":"turn","status":status,"error":{"message":"Failed."}}}),
            );
            let states: Vec<_> = codex
                .protocol
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::Act { state, .. } | Event::SubagentAct { state, .. } => state.as_deref(),
                    _ => None,
                })
                .collect();
            let expected = if stopping || status == "interrupted" {
                "stopped"
            } else {
                "failed"
            };
            assert_eq!(states, [expected], "{sid} {status} {stopping}");
            assert!(
                codex
                    .protocol
                    .commands
                    .stop(&super::super::commands::call_id(sid, "turn", "cmd"))
                    .is_none()
            );
            flush_writes(&mut codex);
            finish_departing(Box::new(codex).stop());
            let stops: Vec<_> = std::fs::read_to_string(capture)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|call| call["method"] == "thread/backgroundTerminals/terminate")
                .map(|call| call["params"].clone())
                .collect();
            assert_eq!(stops, [json!({"threadId":sid,"processId":"100"})]);
        }
    }
}
