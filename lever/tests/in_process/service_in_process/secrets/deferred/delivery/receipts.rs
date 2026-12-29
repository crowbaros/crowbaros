use super::*;

#[test]
fn a_completed_command_cannot_restore_a_late_path_or_value_to_the_main_or_helper_act() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    let (steer, context) = s.steers().pop().unwrap();
    let path = s.private_file(&context, &event);
    let path = path.to_str().unwrap();
    let output = format!("Output {path} {SAMPLE}");
    let (first, second) = output.split_at(output.find("/secrets/").unwrap() + 4);
    let thread = s.thread.clone();
    s.handle.register_subagent("child", None);
    s.handle.push_events([
        HarnessEvent::SteerAnswered { steer, taken: Ok(()) },
        HarnessEvent::Act {
            thread_id: thread.clone(),
            harness_call_id: "shell".into(),
            is_new: true,
            kind: Some("execute".into()),
            title: Some(format!("Read {path}")),
            state: Some("working".into()),
            detail: None,
        },
        HarnessEvent::ActOutput {
            thread_id: thread.clone(),
            harness_call_id: "shell".into(),
            text: first.into(),
        },
        HarnessEvent::ActOutput {
            thread_id: thread.clone(),
            harness_call_id: "shell".into(),
            text: second.into(),
        },
        HarnessEvent::Act {
            thread_id: thread.clone(),
            harness_call_id: "shell".into(),
            is_new: false,
            kind: None,
            title: Some(format!("Read {path}")),
            state: Some("done".into()),
            detail: Some(output.clone()),
        },
        HarnessEvent::SubagentAct {
            thread_id: thread,
            harness_subagent_id: "child".into(),
            subagent_title: Some("Worker".into()),
            harness_call_id: "subcall".into(),
            kind: Some("execute".into()),
            title: Some(format!("Read {path}")),
            state: Some("done".into()),
            detail: Some(output),
        },
        HarnessEvent::SubagentUpdated {
            thread_id: s.thread.clone(),
            harness_subagent_id: "child".into(),
            title: Some(format!("Read {path}")),
            state: Some("failed".into()),
            error: Some(format!("Failure {SAMPLE}")),
            launch: None,
        },
    ]);
    let events = s.service.on_harness_readable(&mut s.log).broadcasts;
    for message in events.iter().map(|b| &b.message) {
        assert_private(message);
        assert!(!message.to_string().contains(path));
    }
    for kind in ["act-output", "act", "subagent-act"] {
        assert!(
            events
                .iter()
                .any(|b| b.message["event"] == kind && b.message.to_string().contains("[redacted]")),
            "{kind}"
        );
    }
    let history = s.resume();
    let turn = &history["turns"][0];
    for act in [&turn["acts"][0], &turn["subagents"][0]["acts"][0]] {
        assert_eq!(act["title"], "Read [redacted]");
        assert_eq!(act["detail"], "Output [redacted] [redacted]");
    }
    assert_eq!(turn["subagents"][0]["title"], "Read [redacted]");
    assert_eq!(turn["subagents"][0]["error"], "Failure [redacted]");
    assert!(!history.to_string().contains(path));
    assert_private(&history);
    s.check_request_storage();
}

#[test]
fn a_retired_late_path_cannot_be_used_as_a_title_or_a_new_private_label() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    let path = s.only_file();
    s.handle
        .push_event(HarnessEvent::SteerUncertain { steer: s.steers()[0].0 });
    s.service.on_harness_readable(&mut s.log);
    assert!(!path.exists());
    let title = drawer_list(&mut s.service, &mut s.log)["threads"][0]["title"].clone();
    s.handle.push_event(HarnessEvent::TitleUpdated {
        thread_id: s.thread.clone(),
        title: format!("Read {}", path.display()),
    });
    let events = s.service.on_harness_readable(&mut s.log);
    assert!(
        events
            .broadcasts
            .iter()
            .all(|b| !b.message.to_string().contains("/secrets/"))
    );
    assert_eq!(drawer_list(&mut s.service, &mut s.log)["threads"][0]["title"], title);
    assert!(!s.resume().to_string().contains("/secrets/"));
    s.handle.push_event(HarnessEvent::TitleUpdated {
        thread_id: s.thread.clone(),
        title: "Pair device".into(),
    });
    s.service.on_harness_readable(&mut s.log);
    assert_eq!(
        drawer_list(&mut s.service, &mut s.log)["threads"][0]["title"],
        "Pair device"
    );
    s.call["arguments"]["label"] = json!(path);
    s.call["arguments"]["clientRequestId"] = json!("other");
    let rejected = s.service.handle_request(5, false, true, &s.call, &mut s.log);
    assert!(rejected.broadcasts.is_empty());
    let reply = rejected.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(!reply.to_string().contains("/secrets/"));
    s.check_request_storage();
}

#[test]
fn a_retry_after_the_model_changes_reports_that_the_files_were_erased() {
    for kind in ["live", "late", "joined"] {
        let (mut s, deferred) = match kind {
            "joined" => {
                let (s, event) = reuse_in_a_later_turn();
                (s, Some(event))
            }
            "late" => {
                let mut s = Session::new("ask-first");
                let event = s.deferred();
                (s, Some(event))
            }
            _ => (Session::new("ask-first"), None),
        };
        let path = if let Some(event) = deferred {
            s.fill(&event);
            s.handle.push_event(HarnessEvent::SteerAnswered {
                steer: s.steers()[0].0,
                taken: Ok(()),
            });
            s.service.on_harness_readable(&mut s.log);
            s.only_file()
        } else {
            s.supply()
        };
        let reader = File::open(&path).unwrap();
        s.handle.push_event(HarnessEvent::ModelSet {
            thread_id: s.thread.clone(),
            turn: None,
            model: "example/different".into(),
            catalog: None,
        });
        s.service.on_harness_readable(&mut s.log);
        assert_erased(&path, reader);
        let retry = s.service.handle_request(5, false, true, &s.call, &mut s.log);
        assert!(retry.broadcasts.is_empty());
        let reply = retry.reply.unwrap();
        assert_eq!(reply["ok"], false);
        assert!(reply["text"].as_str().unwrap().contains("erased"));
        assert!(!reply.to_string().contains("/secrets/"));
        s.call["arguments"]["clientRequestId"] = json!("fresh");
        let next = s.ask();
        assert_eq!(s.answer(&next, Value::Null, "declined")["ok"], false);
        s.check_request_storage();
    }
}

#[test]
fn joining_a_live_helper_card_keeps_the_form_open_for_the_thread() {
    for finish_first in [true, false] {
        let mut s = Session::new("ask-first");
        s.use_helper();
        let event = s.ask();
        s.call["meta_session"] = json!("main");
        let joined = s.service.handle_request(4, false, true, &s.call, &mut s.log);
        assert_pending(&joined.reply.unwrap(), &event);
        assert!(joined.broadcasts.is_empty());
        let replies = s.service.take_peer_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].peer_id, 2);
        assert_pending(&replies[0].message, &event);
        s.service.on_peer_gone(2);
        s.service.on_peer_gone(4);
        s.handle.push_event(HarnessEvent::SubagentUpdated {
            thread_id: s.thread.clone(),
            harness_subagent_id: "helper".into(),
            title: None,
            state: Some("done".into()),
            error: None,
            launch: None,
        });
        s.service.on_harness_readable(&mut s.log);
        if finish_first {
            s.finish();
        }
        assert_eq!(s.resume()["turns"][0]["requests"][0]["secret"], event["secret"]);
        s.fill(&event);
        if finish_first {
            s.follow_up(&event, 2);
        } else {
            assert_eq!(s.steers().len(), 1);
            s.handle.push_event(HarnessEvent::SteerAnswered {
                steer: s.steers()[0].0,
                taken: Ok(()),
            });
            s.service.on_harness_readable(&mut s.log);
            assert_status(&mut s, &event, "provided");
            s.finish();
            s.wake();
            assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
        }
        s.check_request_storage();
    }
}

#[test]
fn a_disconnect_interrupts_the_key_before_the_next_wake() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    s.service.on_peer_gone(2);
    for peer in [4, 5] {
        let again = s.service.handle_request(peer, false, true, &s.call, &mut s.log);
        assert!(again.broadcasts.iter().all(|b| b.message["state"] != "waiting"));
        let reply = again.reply.unwrap();
        assert_eq!(reply["ok"], false);
        assert!(reply["text"].as_str().unwrap().contains("interrupted"));
        s.wake();
    }
    let resume = s.resume();
    let requests = resume["turns"][0]["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["request"], event["request"]);
    assert_eq!(requests[0]["answer"], "interrupted");
    assert_eq!(s.submit(&event, json!({"secret":SAMPLE}))["code"], "no-request");
    s.check_request_storage();
}

#[test]
fn late_private_input_stays_out_of_structured_choices() {
    for in_prompt in [true, false] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.fill(&event);
        let path = s.only_file();
        let hidden = format!("Use {}", path.display());
        let plain = "Use this file".to_owned();
        let (prompt, label) = if in_prompt { (hidden, plain) } else { (plain, hidden) };
        s.handle.push_event(HarnessEvent::PermissionRequested {
            thread_id: s.thread.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 950,
            harness_call_id: String::new(),
            kind: Some("question".into()),
            title: "Choose a file".into(),
            detail: None,
            path: None,
            answers: vec![("yes".into(), label), ("no".into(), "Decline".into())],
            questions: vec![crowbar_protocol::lever::RequestQuestion {
                id: "file".into(),
                header: None,
                prompt,
                multi_select: false,
                options: vec![],
                answer: None,
            }],
        });
        let effects = s.service.on_harness_readable(&mut s.log);
        assert!(
            effects
                .broadcasts
                .iter()
                .all(|frame| frame.message["event"] != "request")
        );
        assert!(
            effects
                .broadcasts
                .iter()
                .all(|frame| !frame.message.to_string().contains("/secrets/"))
        );
        s.check_request_storage();
    }
}

#[test]
fn late_private_input_is_refused_in_a_thread_request_or_a_note() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    rusqlite::Connection::open(s.dir.0.join("lever.db"))
        .unwrap()
        .execute_batch(
            "INSERT INTO projects (id, name) VALUES ('p-book','Book');
             UPDATE threads SET project_state='chosen', project_id='p-book';",
        )
        .unwrap();
    let reason = format!("Use {}", s.only_file().display());
    for (tool, arguments) in [
        ("keep_note", json!({"kind":"fact","text":reason})),
        ("request_thread", json!({"reason":reason})),
    ] {
        s.call["tool"] = json!(tool);
        s.call["arguments"] = arguments;
        let result = s.service.handle_request(6, false, true, &s.call, &mut s.log);
        assert!(result.broadcasts.is_empty(), "{tool}");
        let reply = result.reply.unwrap();
        assert_eq!(reply["ok"], false);
        assert!(reply["text"].as_str().unwrap().contains("private"), "{tool}");
        s.check_request_storage();
    }
}

#[test]
fn late_private_input_is_masked_in_a_failed_follow_up() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.fill(&event);
    let prompt = s.prompt(2);
    let path = s.private_file(&prompt, &event);
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed(format!("Could not use {} with {SAMPLE}", path.display()).into()),
    });
    let effects = s.service.on_harness_readable(&mut s.log);
    let failure = &effects
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "failed")
        .unwrap()
        .message;
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("Could not use [redacted] with [redacted]")
    );
    let history = s.resume();
    assert!(history.to_string().contains("Could not use [redacted] with [redacted]"));
    assert_private(&history);
    s.check_request_storage();
}
