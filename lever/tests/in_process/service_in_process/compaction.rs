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
        assert_eq!(events.len(), 2, "{kind:?}");
        assert_eq!(events[0].message["origin"], "harness");
        assert_eq!(events[1].message["event"], "compaction");
        assert_eq!(events[1].message["state"], "in-progress");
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
        assert_eq!(
            history["turns"][1]["compactions"].as_array().unwrap().len(),
            1,
            "{history}"
        );
        assert_eq!(history["turns"][1]["compactions"][0]["state"], "completed");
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
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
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
        assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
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
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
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
    for (turn, used, expected) in [(3, 950, 0), (4, 400, 0), (5, 820, 2)] {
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
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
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
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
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
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
}

#[test]
fn claude_needs_a_boundary_before_clearing_context() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, thread) = turn(&dir, HarnessKind::ClaudeCode, "ready");
    assert_eq!(svc.compact_after_idle(Duration::from_secs(31), &mut log).len(), 2);
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let commands = svc
        .handle_request(1, true, false, &json!({"op":"commands","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert!(commands.to_string().contains("800 of 1000"), "{commands}");
}

#[test]
fn reasoning_streams_persists_pages_via_read_text_and_stays_out_of_transcript_and_handoff() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_with_config(&dir, full_capabilities(), None, fake_config());
    let sent = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"Explain this"}), &mut log)
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-1", "ask-first");

    let long_thought = format!("Secret reasoning {}", "x".repeat(70 * 1024));
    handle.push_events([
        HarnessEvent::ThoughtChunk {
            thread_id: thread.clone(),
            harness_thought_id: None,
            text: "First ".into(),
        },
        HarnessEvent::ThoughtChunk {
            thread_id: thread.clone(),
            harness_thought_id: None,
            text: long_thought.clone(),
        },
        HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Public answer.".into(),
        },
        HarnessEvent::ThoughtChunk {
            thread_id: thread.clone(),
            harness_thought_id: None,
            text: "Second burst".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let effects = svc.on_harness_readable(&mut log);
    let thought_events: Vec<_> = effects
        .broadcasts
        .iter()
        .filter(|b| b.message["event"] == "thought")
        .collect();
    assert_eq!(thought_events.len(), 3);
    assert_eq!(
        thought_events[0].message["thought"],
        thought_events[1].message["thought"]
    );
    assert_ne!(
        thought_events[0].message["thought"],
        thought_events[2].message["thought"]
    );
    assert_eq!(thought_events[0].message["at"], 0);
    assert_eq!(thought_events[2].message["at"], "Public answer.".len());

    let transcript = svc
        .handle_request(1, true, false, &json!({"op":"transcript","thread":thread}), &mut log)
        .reply
        .unwrap();
    let md = transcript["markdown"].as_str().unwrap();
    assert!(md.contains("Public answer."), "{md}");
    assert!(!md.contains("Secret reasoning"), "{md}");
    assert!(!md.contains("Second burst"), "{md}");

    drop(svc);
    let (mut svc, _, mut log, _) = build_with_config(&dir, full_capabilities(), None, fake_config());
    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let turn0 = &resumed["turns"][0];
    let thoughts = turn0["thoughts"].as_array().unwrap();
    assert_eq!(thoughts.len(), 2, "{turn0}");
    let first_id = thoughts[0]["thought"].as_str().unwrap().to_string();
    let expected_full = format!("First {long_thought}");
    assert!(thoughts[0]["text"].as_str().unwrap().len() <= 64 * 1024);
    assert_eq!(thoughts[1]["text"], "Second burst");
    let cut = turn0["cut"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["text"] == "thought" && c["thought"] == first_id)
        .expect("long thought should be cut on resume");
    assert_eq!(cut["bytes"], expected_full.len() as u64);

    let mut reconstructed = thoughts[0]["text"].as_str().unwrap().to_string();
    while reconstructed.len() < expected_full.len() {
        let slice = svc
            .handle_request(
                1,
                true,
                false,
                &json!({
                    "op": "read-text",
                    "thread": thread,
                    "turn": 1,
                    "text": "thought",
                    "thought": first_id,
                    "offset": reconstructed.len() as u64,
                }),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(slice["reply"], "text", "{slice}");
        reconstructed.push_str(slice["slice"].as_str().unwrap());
    }
    assert_eq!(reconstructed, expected_full);

    let db = crowbar_lever::store::Store::open(&db_path, unix_now()).unwrap();
    let record = db.get_thread(&thread).unwrap().unwrap();
    let rendered = crowbar_lever::handoff::render_thread_handoff_at(&record, "/tmp", None, 64 * 1024, None).unwrap();
    assert!(rendered.contains("Public answer."), "{rendered}");
    assert!(!rendered.contains("Secret reasoning"), "{rendered}");
    assert!(!rendered.contains("Second burst"), "{rendered}");
}

#[test]
fn live_act_output_streams_overlays_on_resume_falls_back_on_finish_and_blocks_share_tools() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, fake_config());
    let sent = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"Watch log"}), &mut log)
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-1", "ask-first");

    handle.push_events([
        HarnessEvent::Act {
            thread_id: thread.clone(),
            harness_call_id: "cmd-1".into(),
            is_new: true,
            kind: Some("command".into()),
            title: Some("tail -f app.log".into()),
            state: Some("working".into()),
            detail: None,
        },
        HarnessEvent::ActOutput {
            thread_id: thread.clone(),
            harness_call_id: "cmd-1".into(),
            text: "line 1\n".into(),
        },
        HarnessEvent::ActOutput {
            thread_id: thread.clone(),
            harness_call_id: "cmd-1".into(),
            text: "line 2\n".into(),
        },
        HarnessEvent::Act {
            thread_id: thread.clone(),
            harness_call_id: "clip-1".into(),
            is_new: true,
            kind: Some("read".into()),
            title: Some("mcp__crowbar__read_clipboard".into()),
            state: Some("working".into()),
            detail: None,
        },
        HarnessEvent::ActOutput {
            thread_id: thread.clone(),
            harness_call_id: "clip-1".into(),
            text: "PRIVATE CLIPBOARD SECRET".into(),
        },
    ]);
    let effects = svc.on_harness_readable(&mut log);
    let out_events: Vec<_> = effects
        .broadcasts
        .iter()
        .filter(|b| b.message["event"] == "act-output")
        .collect();
    assert_eq!(out_events.len(), 2);
    assert_eq!(out_events[0].message["text"], "line 1\n");
    assert_eq!(out_events[1].message["text"], "line 2\n");

    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let acts = resumed["turns"][0]["acts"].as_array().unwrap();
    assert_eq!(acts[0]["detail"], "line 1\nline 2\n");
    assert!(acts[1].get("detail").is_none(), "{acts:?}");

    handle.push_events([
        HarnessEvent::Act {
            thread_id: thread.clone(),
            harness_call_id: "cmd-1".into(),
            is_new: false,
            kind: None,
            title: None,
            state: Some("done".into()),
            detail: None,
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);
    drop(svc);
    let (mut svc, _, mut log, _) = build_with_config(&dir, full_capabilities(), None, fake_config());
    let after_restart = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert_eq!(after_restart["turns"][0]["acts"][0]["detail"], "line 1\nline 2\n");
}

#[test]
fn in_progress_compaction_recovers_as_cancelled_across_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, fake_config());
    let sent = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"Work"}), &mut log)
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-1", "ask-first");

    handle.push_event(HarnessEvent::Compaction {
        status: CompactionStatus::InProgress,
        id: Some("cmp-live".into()),
        session_id: "s-1".into(),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "compaction" && b.message["state"] == "in-progress")
    );
    drop(svc);
    let (mut svc, _, mut log, _) = build_with_config(&dir, full_capabilities(), None, fake_config());
    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let compactions = resumed["turns"][0]["compactions"].as_array().unwrap();
    assert_eq!(compactions.len(), 1, "{resumed}");
    assert_eq!(compactions[0]["state"], "cancelled");
    assert!(compactions[0]["ended"].as_i64().is_some());
}

#[test]
fn child_task_summary_broadcasts_live_activity_and_persists_settled_excerpt() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, child) = assigned_turn(&dir);

    handle.push_event(HarnessEvent::Act {
        thread_id: child.clone(),
        harness_call_id: "review-cmd".into(),
        is_new: true,
        kind: Some("command".into()),
        title: Some("cargo test -p crowbar-lever".into()),
        state: Some("working".into()),
        detail: None,
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.broadcasts.iter().any(|b| {
        b.thread_id == "parent"
            && b.message["event"] == "task"
            && b.message["task"]["activity"] == "cargo test -p crowbar-lever"
    }));

    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Score: 9/10.\n\nNo blockers found.".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);

    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":"parent"}), &mut log)
        .reply
        .unwrap();
    let task = &resumed["turns"][0]["tasks"][0];
    assert_eq!(task["state"], "done", "{task}");
    assert!(task.get("activity").is_none(), "{task}");
    assert_eq!(task["excerpt"], "Score: 9/10. No blockers found.");
}
