// SPDX-License-Identifier: MIT
use super::*;

fn private_service(dir: &TempDir, kind: HarnessKind) -> (Service, FakeHarnessHandle, Log, TempDir) {
    let runtime = TempDir::mounted();
    fs::set_permissions(&runtime.0, fs::Permissions::from_mode(0o700)).unwrap();
    let (mut service, handle, log, _) =
        build_with_config(dir, full_capabilities(), None, HarnessConfig { kind, ..fake_config() });
    service.set_secret_runtime_dir_for_test(runtime.0.clone());
    (service, handle, log, runtime)
}

fn dispatched(handle: &FakeHarnessHandle, thread: &str, expected: u64) -> String {
    handle
        .calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id, text, turn, ..
            } if thread_id == thread && turn == expected => Some(text),
            _ => None,
        })
        .expect("private message dispatched")
}

fn private_path(message: &str) -> PathBuf {
    assert!(message.contains(KEY) && !message.contains(SAMPLE));
    PathBuf::from(message.lines().last().unwrap())
}

#[test]
fn a_model_selected_before_dispatch_gets_the_new_file_and_retires_it_on_the_next_change() {
    let dir = TempDir::new();
    let (mut service, handle, mut log, runtime) = private_service(&dir, HarnessKind::Acp);
    let sent = service
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op":"send","text":"Check","mode":"ask-first","model":"m/two","secrets":attachment()
            }),
            &mut log,
        )
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut service, &handle, &mut log, thread, "main", "ask-first");
    assert!(
        handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SetSessionModel { turn: Some(1), .. }))
    );
    let change = |turn, model: &str| HarnessEvent::ModelSet {
        thread_id: thread.into(),
        turn,
        model: model.into(),
        catalog: None,
    };
    handle.push_event(change(Some(1), "m/two"));
    service.on_harness_readable(&mut log);
    let path = private_path(&dispatched(&handle, thread, 1));
    check_path(&runtime.0, thread, &path, SAMPLE);
    let reader = File::open(&path).unwrap();
    handle.push_event(change(None, "m/three"));
    service.on_harness_readable(&mut log);
    assert_erased(&path, reader);
}

#[test]
fn codex_checks_the_effective_write_scope_for_explicit_named_and_inherited_modes() {
    for (mode, allowed) in [
        ("workspace-write", true),
        ("workspace-write+automatic+network+no-tmp", true),
        ("unrestricted", true),
        ("read-only", false),
        ("read-only+automatic", false),
    ] {
        for inherited in [None, Some(false), Some(true)] {
            let dir = TempDir::new();
            let (mut service, handle, mut log, runtime) = private_service(&dir, HarnessKind::Codex);
            let mut send = json!({"op":"send","text":"Check","mode":mode,"secrets":attachment()});
            if let Some(baseline) = inherited {
                let first = service
                    .handle_request(
                        1,
                        true,
                        false,
                        &json!({"op":"send","text":"First","mode":mode}),
                        &mut log,
                    )
                    .reply
                    .unwrap();
                let thread = first["thread"].as_str().expect("ordinary Codex turn");
                drive_init_and_session(&mut service, &handle, &mut log, thread, "main", mode);
                finish_turn(&mut service, &handle, &mut log, thread, 1);
                let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
                db.execute("UPDATE threads SET mode_named=?1,baseline_instance=harness_instance,baseline=?2,access_config=?2,access_cwd=cwd,access_session_id=harness_session_id,access_instance=harness_instance WHERE id=?3",
                    rusqlite::params![!baseline,mode,thread]).unwrap();
                send.as_object_mut().unwrap().remove("mode");
                send["thread"] = json!(thread);
            }
            let sent = service.handle_request(1, true, false, &send, &mut log).reply.unwrap();
            assert_private(&sent);
            assert_eq!(sent["reply"] == "sent", allowed, "{mode} {inherited:?} {sent}");
            if allowed {
                let thread = sent["thread"].as_str().unwrap();
                let row = service
                    .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
                    .reply
                    .unwrap();
                let text = row["turns"].as_array().unwrap().last().unwrap()["message"]
                    .as_str()
                    .unwrap();
                check_path(&runtime.0, thread, &private_path(text), SAMPLE);
            } else {
                assert_eq!(sent["code"], "refused");
                assert_eq!(fs::read_dir(&runtime.0).unwrap().count(), 0);
            }
        }
    }
}

#[test]
fn changing_model_drops_previous_files_and_keeps_queued_files_for_their_own_messages() {
    let mut s = Session::start("ask-first", attachment());
    let prior = private_path(&dispatched(&s.handle, &s.thread, 1));
    let a = File::open(&prior).unwrap();
    s.handle.set_decline_steer(true);
    let next = s.send(json!({"op":"send","thread":s.thread,"text":"Next","secrets":{KEY:"another-field-β"}}));
    assert_eq!(next["reply"], "queued");
    s.service.on_harness_readable(&mut s.log);
    let queued = s.resume();
    let path = private_path(queued["turns"][0]["queued"][0]["text"].as_str().unwrap());
    let b = File::open(&path).unwrap();
    s.handle.push_event(HarnessEvent::ModelSet {
        thread_id: s.thread.clone(),
        turn: None,
        model: "m/two".into(),
        catalog: None,
    });
    s.service.on_harness_readable(&mut s.log);
    assert_erased(&prior, a);
    check_path(&s.runtime.0, &s.thread, &path, "another-field-β");
    s.finish();
    assert_eq!(private_path(&dispatched(&s.handle, &s.thread, 2)), path);
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&path, b);
}

#[test]
fn retry_after_cleanup_asks_for_reentry_instead_of_sending_a_stale_private_path() {
    let mut s = Session::start("ask-first", attachment());
    let path = private_path(&dispatched(&s.handle, &s.thread, 1));
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed("Check failed".into()),
    });
    s.service.on_harness_readable(&mut s.log);
    s.send(json!({"op":"stop-all"}));
    assert!(!path.exists());
    s.handle.take_calls();
    let retry = s.send(json!({"op":"send","thread":s.thread,"text":"","retry":{"turn":1,"repeat":true}}));
    assert_eq!(retry["code"], "refused");
    assert!(retry["message"].as_str().unwrap().contains("secret"));
    assert!(
        !s.handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn restarting_before_queue_drain_explains_the_missing_value_and_never_dispatches_its_path() {
    let mut s = Session::new("ask-first");
    s.handle.set_decline_steer(true);
    let queued = s.send(json!({"op":"send","thread":s.thread,"text":"Follow up","secrets":attachment()}));
    assert_eq!(queued["reply"], "queued");
    s.service.on_harness_readable(&mut s.log);
    s.service.shutdown(&mut s.log).unwrap();
    let (mut service, handle, mut log, _runtime) = private_service(&s.dir, HarnessKind::Acp);
    service.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","thread":s.thread,"text":"Continue"}),
        &mut log,
    );
    service.on_wake(&mut log);
    drive_init_and_session(&mut service, &handle, &mut log, &s.thread, "main", "ask-first");
    assert_eq!(dispatched(&handle, &s.thread, 2), "Continue");
    let record = service
        .handle_request(1, true, false, &json!({"op":"resume","thread":s.thread}), &mut log)
        .reply
        .unwrap();
    assert_private(&record);
    assert!(
        record.to_string().contains("secret again"),
        "a dropped message needs an explanation"
    );
    assert!(
        !record["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["message"].as_str().unwrap_or_default().contains(KEY))
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::SendPrompt{text,..} if text.contains(KEY)))
    );
}

fn ready_to_move() -> (Session, PathBuf) {
    let mut s = Session::start("ask-first", json!({KEY: "old-example"}));
    let old = private_path(&dispatched(&s.handle, &s.thread, 1));
    s.finish();
    let add = json!({"op":"add-instance","instance":{"id":"other","name":"Other","kind":"acp","program":"example"}});
    assert_eq!(s.send(add)["reply"], "instance");
    catalog::settle_instances(&mut s.service, &mut s.log);
    (s, old)
}

#[test]
fn a_refused_private_move_leaves_the_original_thread_and_its_file_alone() {
    let (mut s, old) = ready_to_move();
    let before = s.resume();
    let request =
        json!({"op":"send","text":"Move","thread":s.thread,"instance":"other","mode":"plan","secrets":attachment()});
    let reply = s.send(request);
    assert_eq!(reply["code"], "refused", "{reply}");
    let after = s.resume();
    assert_eq!(after["instance"], before["instance"]);
    assert_eq!(after["pending_move"], before["pending_move"]);
    assert_eq!(after["turns"], before["turns"]);
    check_path(&s.runtime.0, &s.thread, &old, "old-example");
}

#[test]
fn a_failed_private_file_write_leaves_the_original_thread_and_its_file_alone() {
    let (mut s, old) = ready_to_move();
    let before = s.resume();
    s.service.set_secret_runtime_dir_for_test(old.clone());
    let reply = s.send(json!({"op":"send","text":"Move","thread":s.thread,"instance":"other","mode":"ask-first","secrets":attachment()}));
    assert_eq!(reply["code"], "storage-error", "{reply}");
    let after = s.resume();
    assert_eq!(after["instance"], before["instance"]);
    assert_eq!(after["pending_move"], before["pending_move"]);
    assert_eq!(after["turns"], before["turns"]);
    check_path(&s.runtime.0, &s.thread, &old, "old-example");
}

#[test]
fn a_refused_private_send_leaves_the_harness_turn_working() {
    let mut s = Session::new("plan");
    s.finish();
    s.handle.report_own_turns();
    s.handle.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: s.thread.clone(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn: 1,
            reference: "report-1".into(),
        },
    });
    s.service.on_harness_readable(&mut s.log);
    let before = s.resume();
    assert_eq!(before["turns"][1]["state"], "working", "{before}");
    let reply = s.send(json!({"op":"send","text":"Check","thread":s.thread,"secrets":attachment()}));
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(s.resume()["turns"], before["turns"]);
}

fn begin_move() -> (Session, PathBuf) {
    let (mut s, old) = ready_to_move();
    let sent = s.send(json!({"op":"send","text":"Move","thread":s.thread,"instance":"other","mode":"ask-first","secrets":attachment()}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let path = private_path(s.resume()["turns"][1]["message"].as_str().unwrap());
    assert!(!old.exists());
    drive_harness_start(&mut s.service, &mut s.log, &s.thread);
    s.handle.set_session_mode("other-session", "ask-first");
    s.handle.push_event(HarnessEvent::Initialized);
    s.service.on_harness_readable(&mut s.log);
    (s, path)
}

#[test]
fn a_committed_move_gives_the_new_harness_only_the_new_file() {
    let (mut s, path) = begin_move();
    s.handle.push_event(HarnessEvent::SessionReady {
        thread_id: s.thread.clone(),
        session_id: "other-session".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    s.service.on_harness_readable(&mut s.log);
    assert_eq!(private_path(&dispatched(&s.handle, &s.thread, 2)), path);
    check_path(&s.runtime.0, &s.thread, &path, SAMPLE);
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed(format!("Move failed {SAMPLE}").into()),
    });
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    assert_private(&s.resume());
    s.check_storage();
}

#[test]
fn a_failed_move_cannot_publish_its_private_value_or_keep_an_undelivered_file() {
    let (mut s, path) = begin_move();
    let reader = File::open(&path).unwrap();
    s.handle.push_event(HarnessEvent::SessionFailed {
        thread_id: s.thread.clone(),
        turn: 2,
        failure: format!("Could not open {SAMPLE}").into(),
        no_models: false,
    });
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    let record = s.resume();
    assert_private(&record);
    assert_eq!(record["turns"][1]["state"], "failed");
    assert_erased(&path, reader);
    s.check_storage();
}

fn steering() -> (Session, u64, PathBuf, File) {
    let mut s = Session::new("ask-first");
    let receipt = s.send(json!({"op":"send","thread":s.thread,"text":"Check","secrets":attachment()}));
    assert_eq!(receipt["state"], "steering");
    let (steer, path) = s
        .handle
        .calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::Steer { steer, text, .. } => Some((steer, private_path(&text))),
            _ => None,
        })
        .unwrap();
    let reader = File::open(&path).unwrap();
    (s, steer, path, reader)
}

#[test]
fn a_declined_steer_belongs_to_its_queued_message_even_when_the_model_changes() {
    let (mut s, steer, path, reader) = steering();
    s.handle.push_events([
        HarnessEvent::SteerAnswered {
            steer,
            taken: Err("busy".into()),
        },
        HarnessEvent::ModelSet {
            thread_id: s.thread.clone(),
            turn: None,
            model: "m/two".into(),
            catalog: None,
        },
    ]);
    s.service.on_harness_readable(&mut s.log);
    check_path(&s.runtime.0, &s.thread, &path, SAMPLE);
    s.finish();
    assert_eq!(private_path(&dispatched(&s.handle, &s.thread, 2)), path);
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&path, reader);
}

#[test]
fn stopping_or_archiving_an_unconfirmed_steer_prevents_a_late_decline_from_reusing_the_file() {
    for operation in ["stop", "archive"] {
        let (mut s, steer, path, reader) = steering();
        s.send(json!({"op": operation, "thread": s.thread}));
        assert_erased(&path, reader);
        s.handle.push_events([
            HarnessEvent::SteerAnswered {
                steer,
                taken: Err("busy".into()),
            },
            HarnessEvent::PromptFinished {
                thread_id: s.thread.clone(),
                turn: 1,
                outcome: TurnOutcome::Stopped,
            },
        ]);
        for event in s.service.on_harness_readable(&mut s.log).broadcasts {
            assert_private(&event.message);
            assert_ne!(event.message["state"], "queued");
        }
        assert!(!path.exists());
        assert!(
            !s.handle
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { text, .. } if text.contains(KEY)))
        );
    }
}

#[test]
fn an_uncertain_steer_clears_its_file_but_still_redacts_the_turns_final_error() {
    let (mut s, steer, path, reader) = steering();
    s.handle.push_event(HarnessEvent::SteerUncertain { steer });
    s.service.on_harness_readable(&mut s.log);
    assert_erased(&path, reader);
    s.handle.push_events([
        HarnessEvent::NoteOnce {
            thread_id: s.thread.clone(),
            text: format!("Unable to check {SAMPLE}"),
        },
        HarnessEvent::PromptFinished {
            thread_id: s.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Failed(format!("Check failed {SAMPLE}").into()),
        },
    ]);
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    let record = s.resume();
    assert_private(&record);
    assert!(record.to_string().contains("[redacted]"));
    s.check_storage();
}

#[test]
fn an_access_change_before_the_prompt_prevents_private_dispatch() {
    let dir = TempDir::new();
    let (mut service, handle, mut log, runtime) = private_service(&dir, HarnessKind::Codex);
    let sent = service
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op":"send", "text":"Check", "mode":"workspace-write", "secrets":attachment()
            }),
            &mut log,
        )
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap();
    let resume = json!({"op":"resume","thread":thread});
    let before = service.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
    let path = private_path(before["turns"][0]["message"].as_str().unwrap());
    check_path(&runtime.0, thread, &path, SAMPLE);
    let reader = File::open(&path).unwrap();
    drive_harness_start(&mut service, &mut log, thread);
    handle.set_session_mode("main", "read-only");
    handle.push_event(HarnessEvent::Initialized);
    service.on_harness_readable(&mut log);
    handle.push_events([
        HarnessEvent::AccessChanged {
            thread_id: thread.into(),
            session_id: None,
            mode: "read-only".into(),
            configured: "read-only".into(),
            source: None,
        },
        HarnessEvent::SessionReady {
            thread_id: thread.into(),
            session_id: "main".into(),
            afresh: false,
            catalog: None,
            current_model: None,
        },
    ]);
    service.on_harness_readable(&mut log);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let record = service.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
    assert_private(&record);
    assert_eq!(record["turns"][0]["state"], "failed");
    assert_erased(&path, reader);
}

#[test]
fn a_private_message_at_a_usage_limit_holds_the_queue_without_offering_to_repeat_the_message() {
    use crowbar_lever::harness::Failure;
    use crowbar_protocol::lever::FailureCause;

    let mut s = Session::start("ask-first", attachment());
    s.handle.set_decline_steer(true);
    let next = s.send(json!({"op":"send","thread":s.thread,"text":"List the results"}));
    assert_eq!(next["reply"], "queued");
    s.service.on_harness_readable(&mut s.log);
    s.handle.take_calls();
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed(Failure::new("Out of requests", Some(FailureCause::UsageLimit))),
    });
    let events = s.service.on_harness_readable(&mut s.log);
    let failed = events
        .broadcasts
        .iter()
        .find(|event| event.message["event"] == "failed")
        .unwrap();
    s.service.on_wake(&mut s.log);
    let record = s.resume();
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(record["turns"][0]["queued"][0]["state"], "queued");
    assert!(
        !s.handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    assert!(failed.message["retry"].is_null(), "{}", failed.message);
    assert!(record["turns"][0]["retry"].is_null());
}

#[test]
fn a_private_message_at_the_account_limit_cannot_be_rescheduled_or_sent_elsewhere() {
    let mut s = Session::start("ask-first", attachment());
    let at = unix_now() + 3600;
    let failure = super::super::super::retry::account_limit(Some(at));
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed(failure),
    });
    let events = s.service.on_harness_readable(&mut s.log);
    let failed = events
        .broadcasts
        .iter()
        .find(|v| v.message["event"] == "failed")
        .unwrap();
    assert_eq!(failed.message["failure"]["resets_at"], at);
    s.handle.take_calls();
    for plan in [
        json!({"turn":1,"at":at}),
        json!({"turn":1,"move_to":{"instance":"other","model":"example","cwd":s.dir.0,"mode":"ask-first"}}),
        json!({"turn":1,"repeat":true}),
    ] {
        let result = s.send(json!({"op":"send","thread":s.thread,"retry":plan}));
        assert_eq!(result["code"], "refused", "{result}");
        assert!(result["message"].as_str().unwrap().contains("secret"), "{result}");
    }
    let waits = s.send(json!({"op":"waits","thread":s.thread}));
    assert_eq!(waits["waits"], json!([]));
    assert!(
        !s.handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    assert!(
        failed.message["retry"].is_null(),
        "cannot offer a retry that always refuses"
    );
    assert!(s.resume()["turns"][0]["retry"].is_null());
}
