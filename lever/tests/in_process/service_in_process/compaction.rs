use super::*;
use crowbar_lever::harness::{CompactionStatus, ContextUsage};

fn set_compaction(svc: &mut Service, log: &mut Log, instance: &mut serde_json::Value, enabled: bool) {
    instance["background_compaction"] = json!(enabled);
    let reply = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"update-instance","instance":instance}),
            log,
        )
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "instance", "{reply}");
}

fn turn(dir: &TempDir, kind: HarnessKind, case: &str) -> (Service, FakeHarnessHandle, Log, String) {
    let config = HarnessConfig { kind, ..fake_config() };
    let (mut svc, handle, mut log, _) = build_with_config(dir, full_capabilities(), None, config);
    let mut instance = svc
        .handle_request(1, true, false, &json!({"op":"instances"}), &mut log)
        .reply
        .unwrap()["instances"][0]
        .clone();
    if case != "default" {
        set_compaction(&mut svc, &mut log, &mut instance, true);
    }
    let text = if case == "manual" {
        "/compact keep the plan"
    } else {
        "work"
    };
    let reply = svc
        .handle_request(1, true, false, &json!({"op":"send","text":text}), &mut log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    let thread = reply["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "ask-first");
    handle.take_calls();
    let commands = |advertised: bool| HarnessEvent::Commands {
        thread_id: Some(thread.clone()),
        commands: if advertised {
            vec![HarnessCommand {
                name: "compact".into(),
                ..Default::default()
            }]
        } else {
            vec![]
        },
    };
    let usage = |used| HarnessEvent::ContextUsage {
        session_id: "main".into(),
        usage: Some(ContextUsage {
            used,
            window: 1000,
            compact_at: Some(1000),
        }),
    };
    if case != "commands-late" {
        handle.push_event(commands(case != "missing"));
    }
    if case != "late" {
        handle.push_event(usage(800));
    }
    match case {
        "commands-late" => handle.push_event(commands(true)),
        "withdrawn" => handle.push_event(commands(false)),
        "lower" => handle.push_event(usage(799)),
        "boundary" => handle.push_events([
            HarnessEvent::Compaction {
                status: CompactionStatus::Completed,
                id: Some("compact-1".into()),
                session_id: "main".into(),
            },
            usage(850),
        ]),
        "unknown" => handle.push_event(HarnessEvent::ContextUsage {
            session_id: "main".into(),
            usage: None,
        }),
        _ => {}
    }
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: if case == "failed" {
            TurnOutcome::Failed("failure".into())
        } else {
            TurnOutcome::Done
        },
    });
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    if case == "late" {
        handle.push_event(usage(800));
        svc.on_harness_readable(&mut log);
    }
    if case == "toggle" {
        set_compaction(&mut svc, &mut log, &mut instance, false);
        set_compaction(&mut svc, &mut log, &mut instance, true);
    }
    (svc, handle, log, thread)
}

#[test]
fn idle_compaction_runs_once_on_the_live_session_and_a_follow_up_waits_for_it() {
    for kind in [HarnessKind::ClaudeCode, HarnessKind::Antigravity] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, thread) = turn(
            &dir,
            kind,
            if kind == HarnessKind::ClaudeCode {
                "late"
            } else {
                "ready"
            },
        );
        let commands = svc
            .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
            .reply
            .unwrap();
        assert!(
            commands.to_string().contains("800 of 1000 tokens used · 200 left"),
            "{commands}"
        );
        assert!(svc.compact_after_idle(Duration::from_secs(20), &mut log).is_empty());
        let events = svc.compact_after_idle(Duration::from_secs(31), &mut log);
        assert_eq!(events.len(), 1, "{kind:?}");
        assert_eq!(events[0].message["origin"], "harness");
        assert!(handle.take_calls().iter().any(|c| matches!(c,RecordedCall::SendPrompt {
            turn:2,session_id,context:None,text,..} if session_id=="main" && text=="/compact")));
        let reply = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","thread":thread,"text":"next"}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "queued", "{reply}");
        handle.push_events([
            HarnessEvent::ContextUsage {
                session_id: "main".into(),
                usage: Some(ContextUsage {
                    used: 900,
                    window: 1000,
                    compact_at: Some(1000),
                }),
            },
            HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 2,
                outcome: TurnOutcome::Done,
            },
        ]);
        svc.on_harness_readable(&mut log);
        svc.on_wake(&mut log);
        assert!(
            handle
                .take_calls()
                .iter()
                .any(|c| matches!(c,RecordedCall::SendPrompt {turn:3,text,..} if text=="next"))
        );
        handle.push_event(HarnessEvent::ContextUsage {
            session_id: "main".into(),
            usage: Some(ContextUsage {
                used: 915,
                window: 1000,
                compact_at: Some(1000),
            }),
        });
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 3,
            outcome: TurnOutcome::Done,
        });
        svc.on_harness_readable(&mut log);
        svc.on_wake(&mut log);
        assert!(svc.compact_after_idle(Duration::from_secs(31), &mut log).is_empty());
        let history = svc
            .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
            .reply
            .unwrap();
        assert_eq!(history["turns"][0]["message"], "work", "{history}");
        assert_eq!(history["turns"][1]["origin"], "harness");
        assert_eq!(history["turns"][2]["message"], "next");
    }
}

#[test]
fn idle_compaction_requires_current_usage_an_advertised_command_and_a_completed_turn() {
    for case in [
        "missing",
        "withdrawn",
        "lower",
        "boundary",
        "unknown",
        "toggle",
        "failed",
        "manual",
        "default",
        "stop",
        "stop-all",
        "new-turn",
        "archived",
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::ClaudeCode, case);
        let request = match case {
            "stop" => Some(json!({"op":"stop","thread":thread})),
            "stop-all" => Some(json!({"op":"stop-all"})),
            "new-turn" => Some(json!({"op":"send","thread":thread,"text":"later"})),
            "archived" => Some(json!({"op":"archive","thread":thread})),
            _ => None,
        };
        if let Some(request) = request {
            let reply = svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
            assert_ne!(reply["reply"], "error", "{case} {reply}");
        }
        assert!(
            svc.compact_after_idle(Duration::from_secs(31), &mut log).is_empty(),
            "{case}"
        );
        assert!(
            !handle
                .take_calls()
                .iter()
                .any(|c| matches!(c,RecordedCall::SendPrompt {text,..} if text=="/compact")),
            "{case}"
        );
    }
}

#[test]
fn compaction_resets_the_desktop_baseline_only_on_the_matching_session() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let first = svc.handle_request(1, false, false, &json!({"op":"send","text":"first"}), &mut log);
    let thread = first.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "ask-first");
    handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    for (session, turn) in [("other", 2), ("main", 3), ("main", 4)] {
        handle.push_event(HarnessEvent::Compaction {
            status: CompactionStatus::Completed,
            id: Some("compact-1".into()),
            session_id: session.into(),
        });
        svc.on_harness_readable(&mut log);
        svc.handle_request(
            1,
            false,
            false,
            &json!({"op":"send","thread":thread,"text":"next"}),
            &mut log,
        );
        let context = handle
            .take_calls()
            .into_iter()
            .find_map(|call| match call {
                RecordedCall::SendPrompt { context, .. } => Some(context),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            context.is_some_and(|text| text.contains("<desktop-context>")),
            turn == 3
        );
        finish_turn(&mut svc, &handle, &mut log, &thread, turn);
    }
}

#[test]
fn switching_models_discards_usage_and_idle_compaction() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::Antigravity, "ready");
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: thread.clone(),
        catalog: None,
        current_model: Some("changed".into()),
        current_mode: None,
        effort_changed: false,
    });
    svc.on_harness_readable(&mut log);
    let commands = svc
        .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert!(commands.to_string().contains("compact"), "{commands}");
    assert!(!commands.to_string().contains("tokens used"), "{commands}");
    assert!(svc.compact_after_idle(Duration::from_secs(31), &mut log).is_empty());
}

#[test]
fn stop_interrupts_an_idle_compaction_and_prevents_a_retry() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::ClaudeCode, "ready");
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
    svc.handle_request(1, true, false, &json!({"op":"stop","thread":thread}), &mut log);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::CancelSession {session_id} if session_id == "main"))
    );
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread,
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    assert!(svc.compact_after_idle(Duration::from_secs(31), &mut log).is_empty());
}

fn lifecycle(status: CompactionStatus) -> HarnessEvent {
    HarnessEvent::Compaction {
        session_id: "main".into(),
        id: Some("native".into()),
        status,
    }
}

#[test]
fn native_compaction_preempts_an_idle_request() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = turn(&dir, HarnessKind::Antigravity, "ready");
    handle.push_event(lifecycle(CompactionStatus::InProgress));
    svc.on_harness_readable(&mut log);
    assert!(svc.compact_after_idle(Duration::from_secs(31), &mut log).is_empty());
}

#[test]
fn failed_and_cancelled_compactions_override_end_turn_and_keep_usage() {
    for (status, expected) in [
        (CompactionStatus::Failed, "failed"),
        (CompactionStatus::Cancelled, "stopped"),
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::Antigravity, "ready");
        assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
        handle.push_events([
            lifecycle(CompactionStatus::InProgress),
            lifecycle(status),
            HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 2,
                outcome: TurnOutcome::Done,
            },
        ]);
        svc.on_harness_readable(&mut log);
        let commands = svc
            .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
            .reply
            .unwrap();
        assert!(commands.to_string().contains("800 of 1000"), "{commands}");
        let history = svc
            .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
            .reply
            .unwrap();
        assert_eq!(history["turns"][1]["state"], expected, "{history}");
    }
}

#[test]
fn restarting_lever_does_not_repeat_an_idle_attempt_until_usage_falls() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::ClaudeCode, "ready");
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed("failed".into()),
    });
    svc.on_harness_readable(&mut log);
    drop(svc);
    let config = HarnessConfig {
        kind: HarnessKind::ClaudeCode,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
    let mut instance = svc
        .handle_request(1, true, false, &json!({"op":"instances"}), &mut log)
        .reply
        .unwrap()["instances"][0]
        .clone();
    set_compaction(&mut svc, &mut log, &mut instance, true);
    for (turn, used, expected) in [(3, 950, 0), (4, 400, 0), (5, 820, 1)] {
        let sent = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","thread":thread,"text":"work"}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(sent["turn"], turn, "{sent}");
        if turn == 3 {
            drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "ask-first");
            handle.push_event(HarnessEvent::Commands {
                thread_id: Some(thread.clone()),
                commands: vec![HarnessCommand {
                    name: "compact".into(),
                    ..Default::default()
                }],
            });
        }
        handle.push_event(HarnessEvent::ContextUsage {
            session_id: "main".into(),
            usage: Some(ContextUsage {
                used,
                window: 1000,
                compact_at: Some(1000),
            }),
        });
        finish_turn(&mut svc, &handle, &mut log, &thread, turn);
        svc.on_wake(&mut log);
        assert_eq!(
            svc.compact_after_idle(Duration::from_secs(31), &mut log).len(),
            expected,
            "turn {turn}"
        );
    }
}

#[test]
fn a_claude_prompt_with_an_attachment_is_not_a_compaction_boundary() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::ClaudeCode, "ready");
    let reply = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "/compact",
                "images": [{"mime_type": "image/png", "data_base64": diagram_png(), "label": "diagram.png"}],
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let commands = svc
        .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert!(commands.to_string().contains("800 of 1000"), "{commands}");
}

#[test]
fn command_advertised_after_current_usage_can_arm_idle_compaction() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = turn(&dir, HarnessKind::Antigravity, "commands-late");
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
}

#[test]
fn an_implicit_acp_boundary_keeps_the_new_usage_and_rearms_at_the_next_crossing() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::Antigravity, "ready");
    let usage = |used| HarnessEvent::ContextUsage {
        session_id: "main".into(),
        usage: Some(ContextUsage {
            used,
            window: 1000,
            compact_at: Some(1000),
        }),
    };
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
    handle.push_event(usage(200));
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let commands = svc
        .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert!(commands.to_string().contains("200 of 1000"), "{commands}");
    svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","thread":thread,"text":"continue"}),
        &mut log,
    );
    handle.push_event(usage(850));
    finish_turn(&mut svc, &handle, &mut log, &thread, 3);
    svc.on_wake(&mut log);
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
}

#[test]
fn claude_needs_a_boundary_before_clearing_context() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::ClaudeCode, "ready");
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 1);
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let commands = svc
        .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert!(commands.to_string().contains("800 of 1000"), "{commands}");
}
