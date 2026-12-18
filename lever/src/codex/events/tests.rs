use super::*;

#[test]
fn replay_and_identical_item_ids_in_two_sessions_do_not_mix() {
    let mut p = Protocol::default();
    let change = |path: &str| json!({"type":"fileChange","id":"x","changes":[{"path":path}]});
    p.item("main", false, &change("one"), false);
    p.item("child", true, &change("two"), false);
    p.item("child", true, &change("two"), true);
    p.item("child", true, &change("two"), true);
    assert_eq!(p.events.len(), 3);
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
        Work::CheckPrompt(PromptCheck {
            turn: 1,
            require_review_access: false,
        }),
        Work::Send {
            message: "Read this".into(),
            input: json!([]),
            require_review_access: false,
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
    let deadline = Instant::now() + Duration::from_secs(5);
    while !departing.is_empty() {
        assert!(Instant::now() < deadline, "departing process never ended");
        let now = Instant::now();
        departing.retain_mut(|d| d.advance(now).is_none());
        if !departing.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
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
    assert!(matches!(
        &codex_proto.events[0],
        Event::ActOutput { harness_call_id, text, .. } if harness_call_id == "cmd-1" && text == "stdout line\n"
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
fn same_thread_id_is_an_equivalence_relation_across_case_whitespace_and_uuid_forms() {
    let ids = [
        "source-1",
        "SOURCE-1",
        "  source-1  ",
        "550e8400-e29b-41d4-a716-446655440000",
        "550E8400-E29B-41D4-A716-446655440000",
        "550e8400e29b41d4a716446655440000",
        "{550E8400-E29B-41D4-A716-446655440000}",
        "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
        "URN:UUID:550E8400-E29B-41D4-A716-446655440000",
        "  {550e8400e29b41d4a716446655440000} ",
        "550e8400-e29b-41d4-a716-446655440001",
        "other-thread",
        "🦀🦀🦀🦀",
        "éééééééééé",
    ];
    for a in ids {
        assert!(fork::same_thread_id(a, a), "reflexive failed for {a}");
        for b in ids {
            assert_eq!(
                fork::same_thread_id(a, b),
                fork::same_thread_id(b, a),
                "symmetric failed for {a} and {b}"
            );
            for c in ids {
                if fork::same_thread_id(a, b) && fork::same_thread_id(b, c) {
                    assert!(fork::same_thread_id(a, c), "transitive failed for {a}, {b}, {c}");
                }
            }
        }
    }
    assert!(fork::same_thread_id(
        "550e8400-e29b-41d4-a716-446655440000",
        "URN:UUID:550E8400-E29B-41D4-A716-446655440000"
    ));
    assert!(!fork::same_thread_id(
        "550e8400-e29b-41d4-a716-446655440000",
        "550e8400-e29b-41d4-a716-446655440001"
    ));
}

#[test]
fn fork_discard_id_invariants_hold_across_identities_provenance_and_known_sessions() {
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
            let candidates: Vec<&str> = source_aliases
                .iter()
                .copied()
                .chain(sibling_aliases.iter().copied())
                .chain(fresh_ids.iter().copied())
                .collect();
            let origins: [Option<Value>; 7] = [
                None,
                Some(Value::Null),
                Some(json!(source)),
                Some(json!(source_aliases.last().copied().unwrap())),
                Some(json!("other")),
                Some(json!("")),
                Some(json!(42)),
            ];
            for candidate in &candidates {
                for origin in &origins {
                    let mut thread = serde_json::Map::new();
                    thread.insert("id".into(), json!(candidate));
                    if let Some(origin_val) = origin {
                        thread.insert("forkedFromId".into(), origin_val.clone());
                    }
                    let reply = Value::Object(serde_json::Map::from_iter([("thread".into(), Value::Object(thread))]));
                    let got = fork::discard_id(&fork, &reply);
                    let is_source = fork::same_thread_id(candidate, source);
                    let is_known = known
                        .as_ref()
                        .is_some_and(|list| list.iter().any(|owned| fork::same_thread_id(candidate, owned)));
                    let origin_ok = match origin {
                        None | Some(Value::Null) => true,
                        Some(Value::String(from)) => fork::same_thread_id(from, source),
                        _ => false,
                    };
                    let expected = if known.is_some() && !is_source && !is_known && origin_ok {
                        Some(*candidate)
                    } else {
                        None
                    };
                    assert_eq!(got, expected, "source={source} known={known:?} reply={reply}");
                    if let Some(id) = got {
                        assert!(!id.trim().is_empty());
                        assert!(!fork::same_thread_id(id, &fork.session));
                        assert!(fork.known_sessions.is_some());
                        assert!(
                            !fork
                                .known_sessions
                                .as_ref()
                                .unwrap()
                                .iter()
                                .any(|owned| fork::same_thread_id(id, owned))
                        );
                    }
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
        request_id: 1,
        message: "failed".into(),
        stop_for_access: false,
        deadline: Instant::now() + Duration::from_secs(60),
    });
    assert!(p.discard_timeout().is_some_and(|wait| !wait.is_zero()));
    assert!(!p.discard_timed_out());
    p.discarding_fork = Some(ForkDiscard {
        request_id: 1,
        message: "failed".into(),
        stop_for_access: false,
        deadline: Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap_or_else(Instant::now),
    });
    assert_eq!(p.discard_timeout(), Some(Duration::ZERO));
    assert!(p.discard_timed_out());
}

#[test]
fn post_ready_failure_preserves_forked_session_until_discarded_or_forgotten() {
    let mut codex = test_codex("cat >/dev/null", None);
    codex.protocol.access = Some(
        Access::read(&json!({"config":{"sandbox_mode":"read-only","approval_policy":"never"}}))
            .unwrap()
            .for_cwd("/tmp")
            .for_review("/tmp")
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

    codex.protocol.work = Some(Work::CheckPrompt(PromptCheck {
        turn: 1,
        require_review_access: false,
    }));
    codex.protocol.fail("access check failed");
    assert!(codex.forked_session("fork-1"));

    codex.protocol.turn = Some(1);
    codex.protocol.work = Some(Work::Send {
        message: "hi".into(),
        input: json!([]),
        require_review_access: false,
    });
    codex.protocol.fail("send failed");
    assert!(codex.forked_session("fork-1"));

    codex.forget_session("t-1");
    assert!(!codex.forked_session("fork-1"));

    codex.protocol.session = Some("fork-2".into());
    codex.protocol.forked = true;
    assert!(codex.forked_session("fork-2"));
    codex.discard_fork("fork-2".into(), "discarded".into(), false);
    assert!(!codex.forked_session("fork-2"));

    finish_departing(Box::new(codex).stop());
}

#[test]
fn stop_flushes_fork_archive_without_flushing_unrelated_writes() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-codex-stop-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let case_a = dir.join("a.jsonl");
    let mut codex = test_codex(r#"cat > "$1""#, Some(&case_a));
    codex.protocol.fork_candidate = Some("fork-a".into());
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
    codex.discard_fork("fork-b".into(), "failed".into(), false);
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

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn forget_session_prunes_stale_checks_and_discard_matches_request_id_and_ignores_requests() {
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
        Pending::ReviewTools(Box::new(json!({"thread": {"id": "fork-old"}}))),
    );

    codex.forget_session("t-1");
    assert!(codex.protocol.fork_candidate.is_none());
    assert!(!codex.protocol.pending.contains_key(&goal_id));
    assert!(!codex.protocol.pending.contains_key(&tools_id));
    let old_archive_id = *codex
        .protocol
        .pending
        .iter()
        .find_map(|(id, task)| matches!(task, Pending::DiscardFork).then_some(id))
        .expect("forget_session must queue archive for fork_candidate");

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
    codex.discard_fork("fork-new".into(), "second failure".into(), false);
    let new_archive_id = codex.protocol.discarding_fork.as_ref().unwrap().request_id;
    assert_ne!(old_archive_id, new_archive_id);

    codex.receive(Frame {
        id: Some(json!(old_archive_id)),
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
            Event::SessionFailed { turn: 2, message, .. }
        ] if plain_text.contains("did not archive") && message == "second failure"
    ));

    codex.protocol.events.clear();
    codex.protocol.work = Some(Work::Open {
        turn: 3,
        servers: Vec::new(),
        recovered: false,
    });
    codex.discard_fork("fork-access".into(), "access changed".into(), true);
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
            .any(|e| matches!(e, Event::SessionFailed { turn: 3, message, .. } if message == "access changed"))
    );

    codex.protocol.events.clear();
    codex.protocol.fork_candidate = Some("fork-stale".into());
    codex.ensure_session("t-1", 4, "/tmp", None, &[]);
    assert!(codex.protocol.fork_candidate.is_none());
    assert!(
        codex
            .protocol
            .pending
            .values()
            .any(|task| matches!(task, Pending::DiscardFork))
    );

    codex.protocol.events.clear();
    codex.protocol.fork = Some(crate::harness::NativeFork {
        session: "source-1".into(),
        continuation_key: "key".into(),
        turns: Vec::new(),
        known_sessions: Some(vec!["source-1".into()]),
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
        [Event::SessionFailed { turn: 4, .. }]
    ));

    finish_departing(Box::new(codex).stop());
}
