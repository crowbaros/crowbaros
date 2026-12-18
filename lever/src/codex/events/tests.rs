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
