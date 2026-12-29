mod follow_up;
mod receipts;

use super::*;

impl Session {
    fn only_file(&self) -> PathBuf {
        let directory = self.runtime.0.join("crowbar-lever/secrets").join(&self.thread);
        let mut files = fs::read_dir(directory).unwrap();
        let path = files.next().unwrap().unwrap().path();
        assert!(files.next().is_none());
        path
    }

    fn later_result(&mut self, event: &Value, turn: u64, reason: &str) {
        let context = self.person_message(turn);
        assert!(context.contains(event["request"].as_str().unwrap()));
        assert!(context.contains(&format!(r#""outcome":"{reason}""#)));
        if reason == "uncertain" {
            assert!(context.contains("could not be confirmed"));
            assert!(context.contains("Do not retry it automatically"));
        }
        assert!(!context.contains("/secrets/") && !context.contains(SAMPLE));
        finish_turn(&mut self.service, &self.handle, &mut self.log, &self.thread, turn);
        let again = self.person_message(turn + 1);
        assert!(!again.contains(event["request"].as_str().unwrap()));
        self.check_request_storage();
    }

    fn interrupt(&mut self) {
        self.handle.mark_exited(&self.thread);
        self.handle.close_input(&self.thread);
        self.service.on_wake(&mut self.log);
        self.wake();
    }

    fn use_helper(&mut self) {
        self.handle.register_subagent("helper", None);
        self.handle.push_event(HarnessEvent::SubagentUpdated {
            thread_id: self.thread.clone(),
            harness_subagent_id: "helper".into(),
            title: Some("Helper".into()),
            state: Some("working".into()),
            error: None,
            launch: None,
        });
        self.service.on_harness_readable(&mut self.log);
        self.call["meta_session"] = json!("helper");
    }

    fn report_mode(&mut self, mode: &str) {
        self.handle.set_session_mode("main", mode);
        self.handle.push_event(HarnessEvent::CatalogUpdated {
            thread_id: self.thread.clone(),
            catalog: None,
            current_model: None,
            current_mode: Some(mode.into()),
            effort_changed: false,
        });
        self.service.on_harness_readable(&mut self.log);
    }
}

#[test]
fn a_late_stop_of_an_older_turn_leaves_a_newer_card_and_work_alone() {
    let mut s = Session::new("ask-first");
    let old = s.deferred();
    s.finish();
    s.person_message(2);
    s.call["arguments"]["label"] = json!("Tablet");
    s.call["arguments"]["clientRequestId"] = json!("pair");
    let newer = s.ask();
    assert_eq!(s.send(json!({"op":"stop","thread":s.thread,"turn":1}))["reply"], "ok");
    let resumed = s.resume();
    assert_eq!(resumed["turns"][0]["requests"][0]["answer"], "stopped");
    assert_eq!(resumed["turns"][1]["state"], "working");
    assert_eq!(resumed["turns"][1]["requests"][0]["secret"], newer["secret"]);
    assert_eq!(s.submit(&old, json!({"secret":SAMPLE}))["code"], "no-request");
    let reply = s.answer(&newer, json!({"secret":SAMPLE}), "provided");
    assert_eq!(reply["ok"], true);
    s.check_request_storage();
}

#[test]
fn a_helper_can_reuse_a_key_for_its_own_form_but_cannot_replace_that_form() {
    let mut s = Session::new("ask-first");
    let main = s.deferred();
    s.use_helper();
    s.call["arguments"]["label"] = json!("Tablet");
    let other = s.ask();
    assert_ne!(main["request"], other["request"]);
    s.call["arguments"]["label"] = json!("Phone");
    let conflict = s.service.handle_request(4, false, true, &s.call, &mut s.log);
    assert!(conflict.broadcasts.is_empty());
    let rejected = conflict.reply.unwrap();
    assert_eq!(rejected["ok"], false);
    assert!(rejected["text"].as_str().unwrap().contains("different prompt"));
    assert_eq!(s.send(json!({"op":"stop","thread":s.thread,"turn":1}))["reply"], "ok");
    let resumed = s.resume();
    let cards = resumed["turns"][0]["requests"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert!(cards.iter().all(|r| r["answer"] == "stopped"));
}

#[test]
fn a_current_numbered_stop_closes_the_previous_turn_helpers_card() {
    let mut s = Session::new("ask-first");
    s.use_helper();
    let event = s.deferred();
    s.handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: s.thread.clone(),
        harness_subagent_id: "helper".into(),
        title: None,
        state: Some("done".into()),
        error: None,
        launch: None,
    });
    s.service.on_harness_readable(&mut s.log);
    s.finish();
    s.person_message(2);
    assert_eq!(s.send(json!({"op":"stop","thread":s.thread,"turn":2}))["reply"], "ok");
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "stopped");
    assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["code"], "no-request");
}

#[test]
fn a_retry_of_submitted_input_gets_status_and_never_a_second_delivery() {
    for steer in [true, false] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.handle.set_decline_steer(!steer);
        s.fill(&event);
        for peer in [4, 5, 6] {
            if peer == 5 {
                s.call["arguments"]["reason"] = json!("Try again");
            } else if peer == 6 {
                s.call["arguments"].as_object_mut().unwrap().remove("clientRequestId");
            }
            let again = s.service.handle_request(peer, false, true, &s.call, &mut s.log);
            assert!(again.broadcasts.is_empty());
            let reply = again.reply.unwrap();
            assert_eq!(reply["ok"], true);
            assert!(!reply.to_string().contains("/secrets/"));
            let data: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
            assert_eq!(data["status"], "submitted");
            assert_eq!(data["request"], event["request"]);
        }
        assert_eq!(s.steers().len(), usize::from(steer));
        if steer {
            s.handle.push_event(HarnessEvent::SteerAnswered {
                steer: s.steers()[0].0,
                taken: Ok(()),
            });
            let effects = s.service.on_harness_readable(&mut s.log);
            assert!(
                effects
                    .broadcasts
                    .iter()
                    .any(|b| b.message["request"] == event["request"] && b.message["answer"] == "provided")
            );
        }
        s.finish();
        s.wake();
        if steer {
            assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
        } else {
            s.follow_up(&event, 2);
        }
        s.check_request_storage();
    }
}

#[test]
fn a_harness_echoing_the_late_file_across_chunks_leaves_neither_path_nor_value() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    let (steer, context) = s.steers().pop().unwrap();
    let path = s.private_file(&context, &event);
    let path = path.to_str().unwrap();
    let (prefix, suffix) = path.split_at(path.find("/secrets/").unwrap() + 4);
    let (first, last) = SAMPLE.split_at(5);
    s.handle.push_events([
        HarnessEvent::SteerAnswered { steer, taken: Ok(()) },
        HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: format!("Read {prefix}"),
        },
        HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: format!("{suffix} and {first}"),
        },
        HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: format!("{last}."),
        },
        HarnessEvent::PromptFinished {
            thread_id: s.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let output: String = s
        .service
        .on_harness_readable(&mut s.log)
        .broadcasts
        .iter()
        .filter(|frame| frame.message["event"] == "text")
        .map(|frame| frame.message["text"].as_str().unwrap())
        .collect();
    assert_eq!(output, "Read [redacted] and [redacted].");
    assert_eq!(s.resume()["turns"][0]["answer"], output);
    s.check_request_storage();
}

#[test]
fn a_permission_request_may_show_a_masked_late_file_path() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    let (_, context) = s.steers().pop().unwrap();
    let path = s.private_file(&context, &event);
    let handle = 901;
    s.handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: s.thread.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle,
        harness_call_id: "call-private-file".into(),
        kind: Some("other".into()),
        title: "Read private input".into(),
        detail: Some(format!("pair-tool < {}", path.display())),
        path: None,
        answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
        questions: Vec::new(),
    });
    let effects = s.service.on_harness_readable(&mut s.log);
    let request = effects
        .broadcasts
        .iter()
        .find(|broadcast| broadcast.message["event"] == "request")
        .map(|broadcast| broadcast.message.clone())
        .expect("permission card");
    assert!(!request.to_string().contains(path.to_str().unwrap()));
    assert!(request.to_string().contains("[redacted]"));
    let answered = s.send(json!({
        "op":"answer",
        "thread":s.thread,
        "request":request["request"],
        "answer":"once"
    }));
    assert_eq!(answered["reply"], "ok");
    s.check_request_storage();
}

#[test]
fn the_same_form_in_a_later_turn_receives_status_while_the_answer_waits_for_delivery() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.person_message(2);
    s.handle.set_decline_steer(true);
    s.fill(&event);
    s.call["arguments"]["clientRequestId"] = json!("another-key");
    let again = s.service.handle_request(4, false, true, &s.call, &mut s.log);
    assert!(again.broadcasts.is_empty());
    let reply = again.reply.unwrap();
    assert_eq!(reply["ok"], true);
    assert!(!reply.to_string().contains("/secrets/"));
    let data: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(data["status"], "submitted");
    assert_eq!(data["request"], event["request"]);
    finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
    s.follow_up(&event, 3);
}

#[test]
fn a_decline_reaches_the_live_call_and_only_the_next_prompt() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    let reply = s.answer(&event, Value::Null, "declined");
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("declined"));
    s.finish();
    s.later_result(&event, 2, "declined");
}

#[test]
fn an_interrupted_live_call_is_reported_once() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    s.interrupt();
    let resumed = s.resume();
    assert_eq!(resumed["turns"][0]["state"], "interrupted");
    let card = &resumed["turns"][0]["requests"][0];
    assert_eq!(card["answer"], "interrupted");
    assert!(card.get("secret").is_none());
    s.later_result(&event, 2, "interrupted");
}

#[test]
fn a_live_bridge_that_disconnects_before_the_deadline_leaves_a_reason() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    s.service.on_peer_gone(2);
    s.wake();
    let retry = s.service.handle_request(5, false, true, &s.call, &mut s.log);
    assert!(retry.broadcasts.is_empty());
    assert!(retry.reply.unwrap()["text"].as_str().unwrap().contains("interrupted"));
    let card = &s.resume()["turns"][0]["requests"][0];
    assert_eq!(card["answer"], "interrupted");
    assert!(card.get("secret").is_none());
    s.finish();
    s.later_result(&event, 2, "interrupted");
}

#[test]
fn a_deferred_card_survives_interruption_and_starts_one_follow_up() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.interrupt();
    let resumed = s.resume();
    assert_eq!(resumed["turns"][0]["state"], "interrupted");
    assert_eq!(resumed["turns"][0]["requests"][0]["secret"], event["secret"]);
    s.fill(&event);
    s.follow_up(&event, 2);
}

#[test]
fn learning_the_model_when_a_session_opens_preserves_private_input() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.interrupt();
    s.fill(&event);
    s.establish_session("main", Some("example/first".into()));
    assert!(s.only_file().exists());
    s.follow_up(&event, 2);
}

#[test]
fn the_first_session_model_binds_an_open_card_and_a_later_change_closes_it() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.interrupt();
    let sent = s.send(json!({"op":"send","thread":s.thread,"text":"Continue"}));
    assert_eq!(sent["turn"], 2);
    s.establish_session("main", Some("example/first".into()));
    wait_for_project_prompt(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
    assert_eq!(s.resume()["turns"][0]["requests"][0]["secret"], event["secret"]);
    for model in ["example/second", "example/first"] {
        s.handle.push_event(HarnessEvent::ModelSet {
            thread_id: s.thread.clone(),
            turn: None,
            model: model.into(),
            catalog: None,
        });
    }
    s.service.on_harness_readable(&mut s.log);
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "model_changed");
    assert_eq!(s.submit(&event, json!({"secret":SAMPLE}))["code"], "no-request");
    assert!(!s.runtime.0.join("crowbar-lever/secrets").exists());
    s.check_request_storage();
}

#[test]
fn a_new_session_cannot_receive_input_submitted_for_the_previous_one() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.interrupt();
    s.fill(&event);
    let path = s.only_file();
    let reader = File::open(&path).unwrap();
    s.establish_session("replacement", Some("example/first".into()));
    s.wake();
    assert_erased(&path, reader);
    assert!(s.steers().is_empty());
    assert!(!s.handle.calls().iter().any(|call| matches!(call,
        RecordedCall::SendPrompt {context: Some(context), ..} if context.contains("/secrets/"))));
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "session_changed");
    s.later_result(&event, 3, "session_changed");
}

#[test]
fn changing_mode_closes_stale_cards_before_the_same_form_can_be_requested_again() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.report_mode("ask-first");
    assert_eq!(s.resume()["turns"][0]["requests"][0]["secret"], event["secret"]);
    s.report_mode("full-access");
    let old = &s.resume()["turns"][0]["requests"][0];
    assert_eq!(old["answer"], "access_changed");
    assert!(old.get("secret").is_none());
    s.report_mode("ask-first");
    let context = s.person_message(2);
    assert!(context.contains("access_changed"));
    let again = s.ask();
    assert_ne!(again["request"], event["request"]);
    assert_eq!(s.submit(&event, json!({"secret":SAMPLE}))["code"], "no-request");
    assert_eq!(s.answer(&again, Value::Null, "declined")["ok"], false);
    s.check_request_storage();
}

#[test]
fn an_idle_thread_cannot_be_deleted_between_submission_and_delivery() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["reply"], "ok");
    let request = json!({"op":"delete","thread":s.thread});
    let out = s.service.handle_request(4, true, false, &request, &mut s.log);
    assert_eq!(out.reply.unwrap()["code"], "working");
    assert!(out.broadcasts.iter().all(|event| event.message["event"] != "note"));
    s.follow_up(&event, 2);
}

#[test]
fn a_cancelled_submission_is_erased_and_its_loss_reaches_only_the_next_prompt() {
    for (action, reason) in [("stop", "stopped"), ("archive", "archived"), ("mode", "access_changed")] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.finish();
        assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["reply"], "ok");
        let path = s.only_file();
        let reader = File::open(&path).unwrap();
        if action == "mode" {
            s.report_mode("full-access");
            s.report_mode("ask-first");
        } else {
            let reply = s.send(json!({"op":action,"thread":s.thread}));
            assert_ne!(reply["reply"], "error");
            if action == "archive" {
                s.send(json!({"op":"archive","thread":s.thread,"archived":false}));
            }
        }
        s.wake();
        assert_erased(&path, reader);
        assert!(s.steers().is_empty());
        s.later_result(&event, 2, reason);
    }
}

#[test]
fn after_a_confirmed_steer_the_same_form_can_collect_a_correction_with_a_fresh_key() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    s.handle.push_event(HarnessEvent::SteerAnswered {
        steer: s.steers()[0].0,
        taken: Ok(()),
    });
    s.service.on_harness_readable(&mut s.log);
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
    assert_status(&mut s, &event, "provided");
    s.call["arguments"]["clientRequestId"] = json!("correction");
    let correction = s.ask();
    assert_ne!(event["request"], correction["request"]);
    assert_eq!(s.answer(&correction, Value::Null, "declined")["ok"], false);
    assert_eq!(s.steers().len(), 1);
}

#[test]
fn stopping_an_older_helper_cannot_cancel_a_newer_finished_turns_open_card() {
    for submitted in [false, true] {
        let mut s = Session::new("ask-first");
        s.use_helper();
        s.finish();
        s.person_message(2);
        s.call["meta_session"] = json!("main");
        let event = s.ask();
        s.service.age_confirmations_for_test(Duration::from_secs(201));
        let out = s.service.on_wake(&mut s.log);
        let reply = out.replies.iter().find(|r| r.peer_id == 2).unwrap();
        assert_pending(&reply.message, &event);
        s.service.on_peer_gone(2);
        finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
        assert_eq!(s.resume()["turns"][1]["requests"][0]["secret"], event["secret"]);
        if submitted {
            assert_eq!(s.submit(&event, json!({"secret":SAMPLE}))["reply"], "ok");
        }
        assert_eq!(s.send(json!({"op":"stop","thread":s.thread,"turn":1}))["reply"], "ok");
        s.wake();
        let resumed = s.resume();
        let card = &resumed["turns"][1]["requests"][0];
        if submitted {
            assert!(matches!(
                card["answer"].as_str(),
                Some("submitted" | "delivering" | "provided")
            ));
            assert!(s.only_file().is_file());
        } else {
            assert_eq!(card["secret"], event["secret"]);
            assert_eq!(s.submit(&event, Value::Null)["reply"], "ok");
        }
    }
}

#[test]
fn a_mode_change_cannot_settle_an_uncertain_steer_as_unsent() {
    for change_first in [true, false] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.fill(&event);
        let steer = s.steers()[0].0;
        let path = s.only_file();
        let reader = File::open(&path).unwrap();
        if change_first {
            s.report_mode("full-access");
            assert!(!path.exists());
        }
        s.handle.push_event(HarnessEvent::SteerUncertain { steer });
        s.service.on_harness_readable(&mut s.log);
        if !change_first {
            s.report_mode("full-access");
        }
        s.finish();
        s.wake();
        assert_erased(&path, reader);
        assert_eq!(s.steers().len(), 1);
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "uncertain");
        s.later_result(&event, 2, "uncertain");
    }
}

fn reuse_in_a_later_turn() -> (Session, Value) {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.person_message(2);
    s.call["arguments"]["clientRequestId"] = json!("second");
    let again = s.service.handle_request(4, false, true, &s.call, &mut s.log);
    assert!(again.broadcasts.is_empty());
    assert_pending(&again.reply.unwrap(), &event);
    (s, event)
}

#[test]
fn a_reused_card_keeps_its_later_callers_key_bound_to_one_form() {
    let (mut s, _) = reuse_in_a_later_turn();
    s.call["arguments"]["label"] = json!("Phone");
    let other = s.service.handle_request(5, false, true, &s.call, &mut s.log);
    assert!(other.broadcasts.is_empty());
    let reply = other.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("different prompt"));
}

#[test]
fn a_reused_card_preserves_its_decline_for_the_later_caller() {
    let (mut s, event) = reuse_in_a_later_turn();
    assert_eq!(s.submit(&event, Value::Null)["reply"], "ok");
    let other = s.service.handle_request(5, false, true, &s.call, &mut s.log);
    assert!(other.broadcasts.is_empty());
    let reply = other.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("declined"));
}

#[test]
fn an_uncertain_steer_is_reported_once_even_across_a_restart() {
    for action in ["uncertain", "restart", "shutdown", "harness exit"] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.fill(&event);
        let steer = s.steers()[0].0;
        let path = s.only_file();
        let reader = File::open(&path).unwrap();
        if matches!(action, "restart" | "shutdown") {
            if action == "restart" {
                drop(s.service);
            } else {
                s.service.shutdown(&mut s.log).unwrap();
            }
            (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
            s.service.set_secret_runtime_dir_for_test(s.runtime.0.clone());
        } else if action == "harness exit" {
            s.interrupt();
        } else {
            s.handle.push_event(HarnessEvent::SteerUncertain { steer });
            s.service.on_harness_readable(&mut s.log);
            let retry = s.service.handle_request(4, false, true, &s.call, &mut s.log);
            assert!(retry.broadcasts.is_empty());
            let reply = retry.reply.unwrap();
            assert_eq!(reply["ok"], false);
            assert!(reply["text"].as_str().unwrap().contains("could not confirm"));
            assert!(!reply.to_string().contains("/secrets/"));
            s.finish();
        }
        s.wake();
        assert_erased(&path, reader);
        assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
        s.later_result(&event, 2, "uncertain");
    }
}

#[test]
fn an_unsent_follow_up_loses_its_files_if_the_session_cannot_start() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.interrupt();
    s.fill(&event);
    let path = s.only_file();
    let reader = File::open(&path).unwrap();
    drive_harness_start(&mut s.service, &mut s.log, &s.thread);
    s.handle.push_event(HarnessEvent::Initialized);
    s.service.on_harness_readable(&mut s.log);
    s.handle.push_event(HarnessEvent::SessionFailed {
        thread_id: s.thread.clone(),
        turn: 2,
        failure: "Session unavailable".into(),
        no_models: false,
    });
    s.service.on_harness_readable(&mut s.log);
    s.wake();
    assert_erased(&path, reader);
    assert!(s.steers().is_empty());
    s.later_result(&event, 3, "undelivered");
}

#[test]
fn a_queued_answer_is_erased_on_delete_when_the_harness_is_off() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    let mut instance = s.send(json!({"op":"instances"}))["instances"][0].clone();
    assert_eq!(instance["id"], "fake");
    instance["enabled"] = json!(false);
    assert_eq!(
        s.send(json!({"op":"update-instance","instance":instance}))["reply"],
        "instance"
    );
    catalog::settle_instances(&mut s.service, &mut s.log);
    s.fill(&event);
    let path = s.only_file();
    let reader = File::open(&path).unwrap();
    let resumed = s.resume();
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 1);
    assert_eq!(resumed["turns"][0]["requests"][0]["answer"], "submitted");
    let request = json!({"op":"delete","thread":s.thread});
    let out = s.service.handle_request(4, true, false, &request, &mut s.log);
    assert_eq!(out.reply.unwrap()["reply"], "deleted");
    assert!(
        out.broadcasts
            .iter()
            .any(|b| b.message["request"] == event["request"] && b.message["answer"] == "deleted")
    );
    assert!(out.broadcasts.iter().all(|b| b.message["event"] != "note"));
    assert_erased(&path, reader);
    assert_eq!(s.resume()["code"], "no-thread");
    s.wake();
    assert!(s.steers().is_empty());
    s.check_request_storage();
}

#[test]
fn delete_protects_a_starting_follow_up_and_an_in_flight_steer() {
    for steering in [false, true] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        if !steering {
            s.interrupt();
        }
        s.fill(&event);
        let path = s.only_file();
        let reply = s.send(json!({"op":"delete","thread":s.thread}));
        assert_eq!(reply["code"], "working");
        assert!(path.is_file());
        if steering {
            s.handle.push_event(HarnessEvent::SteerAnswered {
                steer: s.steers()[0].0,
                taken: Ok(()),
            });
            s.service.on_harness_readable(&mut s.log);
            s.finish();
            assert_eq!(s.steers().len(), 1);
        } else {
            assert_eq!(s.follow_up(&event, 2), path);
        }
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
    }
}

#[test]
fn an_uncertain_steer_blocks_the_form_on_the_receiving_turn_with_or_without_a_key() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.person_message(2);
    s.fill(&event);
    s.handle
        .push_event(HarnessEvent::SteerUncertain { steer: s.steers()[0].0 });
    s.service.on_harness_readable(&mut s.log);
    for key in [None, Some("other"), Some("sign-in")] {
        let mut call = s.call.clone();
        call["arguments"]["reason"] = json!("Try again");
        if let Some(key) = key {
            call["arguments"]["clientRequestId"] = json!(key);
        } else {
            call["arguments"].as_object_mut().unwrap().remove("clientRequestId");
        }
        let retry = s.service.handle_request(4, false, true, &call, &mut s.log);
        assert!(retry.broadcasts.is_empty());
        let reply = retry.reply.unwrap();
        assert_eq!(reply["ok"], false);
        assert!(reply["text"].as_str().unwrap().contains("could not confirm"));
        assert!(!reply.to_string().contains("/secrets/"));
    }
    assert_eq!(s.steers().len(), 1);
    finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
    assert!(s.person_message(3).contains("could not be confirmed"));
    let correction = s.ask();
    assert_ne!(correction["request"], event["request"]);
    assert_eq!(s.answer(&correction, Value::Null, "declined")["ok"], false);
    s.check_request_storage();
}

#[test]
fn only_the_requesting_live_call_can_replay_private_paths() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    let original = s.call.clone();
    let result = s.answer(&event, json!({"secret":SAMPLE}), "provided");
    assert!(result.to_string().contains("/secrets/"));
    s.use_helper();
    let helper_call = s.call.clone();
    let again = s.service.handle_request(4, false, true, &helper_call, &mut s.log);
    let helper_event = again
        .broadcasts
        .iter()
        .find(|broadcast| broadcast.message["event"] == "request")
        .map(|broadcast| broadcast.message.clone())
        .expect("helper gets a new card after the original was answered");
    assert_ne!(helper_event["request"], event["request"]);
    assert_eq!(s.submit(&helper_event, Value::Null)["reply"], "ok");
    let replies = s.service.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 4);
    assert_eq!(replies[0].message["ok"], false);
    assert!(replies[0].message["text"].as_str().unwrap().contains("declined"));
    s.call = original.clone();
    let mut echo = s.call.clone();
    echo["arguments"]["clientRequestId"] = json!("echo");
    echo["arguments"]["label"] = json!(s.only_file());
    let rejected = s.service.handle_request(8, false, true, &echo, &mut s.log);
    assert!(rejected.broadcasts.is_empty());
    assert_eq!(rejected.reply.unwrap()["ok"], false);
    assert_eq!(
        s.service
            .handle_request(5, false, true, &original, &mut s.log)
            .reply
            .unwrap(),
        result
    );
    s.check_request_storage();
}

fn assert_status(s: &mut Session, event: &Value, expected: &str) {
    let again = s.service.handle_request(6, false, true, &s.call, &mut s.log);
    assert!(again.broadcasts.is_empty());
    let reply = again.reply.unwrap();
    assert_eq!(reply["ok"], true);
    assert_private(&reply);
    assert!(!reply.to_string().contains("/secrets/"));
    let data: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(data["status"], expected);
    assert_eq!(data["request"], event["request"]);
    assert_eq!(data["label"], event["title"]);
    assert!(data.get("file").is_none() && data.get("files").is_none());
}

#[test]
fn later_callers_of_an_open_or_submitted_form_get_a_final_path_free_receipt() {
    let (mut s, event) = reuse_in_a_later_turn();
    s.fill(&event);
    assert_status(&mut s, &event, "submitted");
    s.call["arguments"]["clientRequestId"] = json!("third");
    assert_status(&mut s, &event, "submitted");
    s.handle.push_event(HarnessEvent::SteerAnswered {
        steer: s.steers()[0].0,
        taken: Ok(()),
    });
    s.service.on_harness_readable(&mut s.log);
    for key in ["third", "second"] {
        s.call["arguments"]["clientRequestId"] = json!(key);
        assert_status(&mut s, &event, "provided");
        let mut other = s.call.clone();
        other["arguments"]["label"] = json!("Tablet");
        let retry = s.service.handle_request(7, false, true, &other, &mut s.log);
        assert!(retry.broadcasts.is_empty());
        assert!(
            retry.reply.unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("different prompt")
        );
    }
    s.call["arguments"].as_object_mut().unwrap().remove("clientRequestId");
    let correction = s.ask();
    assert_ne!(event["request"], correction["request"]);
    assert_eq!(s.answer(&correction, Value::Null, "declined")["ok"], false);
    assert_eq!(s.steers().len(), 1);
    s.check_request_storage();
}

#[test]
fn retiring_a_steer_in_the_same_batch_distinguishes_a_refusal_from_a_late_acknowledgement() {
    for refused in [true, false] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.fill(&event);
        let steer = s.steers()[0].0;
        let path = s.only_file();
        let reader = File::open(&path).unwrap();
        let change = HarnessEvent::ModelSet {
            thread_id: s.thread.clone(),
            turn: None,
            model: "example/different".into(),
            catalog: None,
        };
        let ack = HarnessEvent::SteerAnswered {
            steer,
            taken: if refused {
                Err("Could not accept".into())
            } else {
                Ok(())
            },
        };
        s.handle
            .push_events(if refused { [ack, change] } else { [change, ack] });
        let effects = s.service.on_harness_readable(&mut s.log);
        assert_erased(&path, reader);
        let expected = if refused { "model_changed" } else { "uncertain" };
        let receipts: Vec<_> = effects
            .broadcasts
            .iter()
            .filter(|b| b.message["request"] == event["request"])
            .collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].message["answer"], expected);
        let warnings = effects
            .broadcasts
            .iter()
            .filter(|b| b.message.to_string().contains("couldn’t confirm"))
            .count();
        assert_eq!(warnings, usize::from(!refused));
        s.finish();
        s.wake();
        assert_eq!(s.steers().len(), 1);
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], expected);
        s.later_result(&event, 2, expected);
    }
}
