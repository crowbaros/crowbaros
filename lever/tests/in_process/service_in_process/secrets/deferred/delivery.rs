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
        for peer in [4, 5] {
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
            s.service.on_harness_readable(&mut s.log);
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
    drive_harness_start(&mut s.service, &mut s.log, &s.thread);
    s.handle.set_session_mode("main", "ask-first");
    s.handle.push_event(HarnessEvent::Initialized);
    s.service.on_harness_readable(&mut s.log);
    s.handle.push_event(HarnessEvent::SessionReady {
        thread_id: s.thread.clone(),
        session_id: "main".into(),
        afresh: false,
        catalog: None,
        current_model: Some("example/first".into()),
    });
    s.service.on_harness_readable(&mut s.log);
    assert!(s.only_file().exists());
    s.follow_up(&event, 2);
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
fn an_uncertain_steer_is_reported_once_even_across_a_restart() {
    for restart in [false, true] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.fill(&event);
        let steer = s.steers()[0].0;
        if restart {
            drop(s.service);
            (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
            s.service.set_secret_runtime_dir_for_test(s.runtime.0.clone());
        } else {
            s.handle.push_event(HarnessEvent::SteerUncertain { steer });
            s.service.on_harness_readable(&mut s.log);
            s.finish();
        }
        s.wake();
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
