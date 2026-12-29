mod delivery;

use super::*;

pub(super) fn assert_pending(reply: &Value, event: &Value) {
    assert_eq!(reply["ok"], true);
    let answer: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(answer["status"], "pending");
    assert_eq!(answer["request"], event["request"]);
    assert_eq!(answer["label"], event["title"]);
    assert_eq!(answer["expires_at"], event["secret"]["expires_at"]);
    assert!(answer["message"].as_str().unwrap().contains("do not ask again"));
    assert!(answer.get("file").is_none());
}

impl Session {
    fn deferred(&mut self) -> Value {
        let now = unix_now();
        let event = self.ask();
        let expiry = event["secret"]["expires_at"].as_i64().unwrap();
        assert!((now + 3600..=unix_now() + 3600).contains(&expiry));
        self.service.age_confirmations_for_test(Duration::from_secs(201));
        let effects = self.service.on_wake(&mut self.log);
        assert!(effects.broadcasts.iter().all(|b| b.message["event"] != "request"));
        let replies = effects.replies.iter().filter(|r| r.peer_id == 2).collect::<Vec<_>>();
        assert_eq!(replies.len(), 1);
        assert_pending(&replies[0].message, &event);
        self.service.on_peer_gone(2);
        self.wake();
        let resumed = self.resume();
        let request = resumed["turns"][0]["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["request"] == event["request"])
            .unwrap();
        assert_eq!(request["secret"], event["secret"]);
        self.handle.take_calls();
        event
    }

    fn wake(&mut self) {
        let effects = self.service.on_wake(&mut self.log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != 2));
        for broadcast in effects.broadcasts {
            assert_private(&broadcast.message);
            assert!(!broadcast.message.to_string().contains("/secrets/"));
        }
    }

    fn submit(&mut self, event: &Value, values: Value) -> Value {
        let message = json!({"op":"answer-secret","thread":self.thread,"request":event["request"],"values":values});
        self.send(message)
    }

    fn fill(&mut self, event: &Value) {
        let message =
            json!({"op":"answer-secret","thread":self.thread,"request":event["request"],"values":{"secret":SAMPLE}});
        let accepted = self.service.handle_request(1, true, false, &message, &mut self.log);
        assert_eq!(accepted.reply.unwrap()["reply"], "ok");
        let receipt = &accepted
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        assert_eq!(receipt["answer"], "submitted");
        assert_eq!(receipt["request"], event["request"]);
        assert!(receipt.get("secret").is_none());
        assert_private(receipt);
        assert!(!receipt.to_string().contains("/secrets/"));
        assert_eq!(self.submit(event, json!({"secret": SAMPLE}))["code"], "no-request");
        assert!(self.service.take_peer_replies().is_empty());
        for _ in 0..3 {
            self.wake();
        }
    }

    fn establish_session(&mut self, id: &str, current_model: Option<String>) {
        drive_harness_start(&mut self.service, &mut self.log, &self.thread);
        self.handle.set_session_mode(id, "ask-first");
        self.handle.push_event(HarnessEvent::Initialized);
        self.service.on_harness_readable(&mut self.log);
        self.handle.push_event(HarnessEvent::SessionReady {
            thread_id: self.thread.clone(),
            session_id: id.into(),
            afresh: false,
            catalog: None,
            current_model,
        });
        self.service.on_harness_readable(&mut self.log);
    }

    fn prompt(&mut self, turn: u64) -> String {
        if !self.handle.calls().iter().any(|call| {
            matches!(call,
            RecordedCall::SendPrompt {turn: sent, ..} if *sent == turn)
        }) {
            let model = self.resume()["model"].as_str().map(str::to_owned);
            self.establish_session("main", model);
        }
        wait_for_project_prompt(&mut self.service, &self.handle, &mut self.log, &self.thread, turn);
        let prompts: Vec<_> = self
            .handle
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                RecordedCall::SendPrompt {
                    turn: sent, context, ..
                } if sent == turn => Some(context.unwrap_or_default()),
                _ => None,
            })
            .collect();
        assert_eq!(prompts.len(), 1);
        prompts.into_iter().next().unwrap()
    }

    fn steers(&self) -> Vec<(u64, String)> {
        self.handle
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                RecordedCall::Steer {
                    steer,
                    thread_id,
                    session_id,
                    text,
                    ..
                } => {
                    assert_eq!(thread_id, self.thread);
                    assert_eq!(session_id, "main");
                    Some((steer, text))
                }
                _ => None,
            })
            .collect()
    }

    fn private_file(&self, context: &str, event: &Value) -> PathBuf {
        assert!(!context.contains(SAMPLE));
        let data: Value = context
            .lines()
            .find_map(|line| {
                serde_json::from_str::<Value>(line)
                    .ok()
                    .filter(|value| value.get("input").is_some())
            })
            .expect("private input context");
        assert_eq!(data["request"], event["request"]);
        assert_eq!(data["turn"], 1);
        assert_eq!(data["label"], event["title"]);
        let path = PathBuf::from(data["input"]["file"].as_str().unwrap());
        check_path(&self.runtime.0, &self.thread, &path, SAMPLE);
        path
    }

    fn follow_up(&mut self, event: &Value, turn: u64) -> PathBuf {
        self.wake();
        let resumed = self.resume();
        assert_private(&resumed);
        assert!(!resumed.to_string().contains("/secrets/"));
        let turns = resumed["turns"].as_array().unwrap();
        assert_eq!(turns.len() as u64, turn);
        let last = turns.last().unwrap();
        assert_eq!(last["origin"], "private-input");
        assert_eq!(last["message"], "Private input provided for turn 1.");
        let context = self.prompt(turn);
        let path = self.private_file(&context, event);
        finish_turn(&mut self.service, &self.handle, &mut self.log, &self.thread, turn);
        self.wake();
        assert_eq!(self.resume()["turns"].as_array().unwrap().len() as u64, turn);
        self.check_request_storage();
        path
    }

    fn person_message(&mut self, turn: u64) -> String {
        let reply = self.send(json!({"op":"send","thread":self.thread,"text":"Continue"}));
        assert_eq!(reply["turn"], turn, "{reply}");
        self.prompt(turn)
    }
}

#[test]
fn a_late_answer_does_not_give_the_follow_up_permission_to_search_other_projects() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.fill(&event);
    s.wake();
    s.prompt(2);
    let (auth, session) = mcp_credentials(&s.handle, &s.thread);
    let call = json!({"op":"mcp-call","auth":auth,"session":session,"meta_session":"main",
        "tool":"list_threads","arguments":{"search":"draft"}});
    let out = s.service.handle_request(15, false, true, &call, &mut s.log);
    let reply = out.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("person started"));
    let mut requests = out
        .broadcasts
        .iter()
        .filter(|frame| frame.message["event"] == "request");
    let receipt = &requests.next().unwrap().message;
    assert_eq!(receipt["request"], event["request"]);
    assert_eq!(receipt["answer"], "provided");
    assert!(requests.next().is_none());
    for frame in out.broadcasts {
        assert_private(&frame.message);
        assert!(!frame.message.to_string().contains("/secrets/"));
    }
    let history = s.resume();
    assert_eq!(history["turns"][1]["requests"].as_array().unwrap().len(), 0);
    finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
}

#[test]
fn an_attachment_and_a_late_private_reply_keep_separate_receipts_until_stop() {
    let mut s = Session::start("ask-first", json!({"Account": LOGIN}));
    let first = s.resume();
    let attached = PathBuf::from(first["turns"][0]["message"].as_str().unwrap().lines().last().unwrap());
    check_path(&s.runtime.0, &s.thread, &attached, LOGIN);
    let mut reader = File::open(&attached).unwrap();
    let event = s.deferred();
    s.finish();
    s.fill(&event);
    let context = s.prompt(2);
    let late = s.private_file(&context, &event);
    let late_reader = File::open(&late).unwrap();
    assert_ne!(attached, late);
    check_path(&s.runtime.0, &s.thread, &attached, LOGIN);
    let path = late.to_str().unwrap();
    for text in [format!("{LOGIN} and {SAMPLE} from "), path.to_owned()] {
        s.handle.push_event(HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text,
        });
        for broadcast in s.service.on_harness_readable(&mut s.log).broadcasts {
            assert_private(&broadcast.message);
            assert!(!broadcast.message.to_string().contains(path));
        }
    }
    finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
    s.wake();
    let resumed = s.resume();
    assert_private(&resumed);
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 2);
    assert_eq!(resumed["turns"][0]["requests"][0]["answer"], "provided");
    assert_eq!(resumed["turns"][1]["origin"], "private-input");
    assert!(
        resumed["turns"][0]["message"]
            .as_str()
            .unwrap()
            .contains(attached.to_str().unwrap())
    );
    assert!(!resumed.to_string().contains(path));
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&late, late_reader);
    assert!(!attached.exists());
    let mut contents = Vec::new();
    reader.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, vec![0; LOGIN.len()]);
    s.check_storage();
    s.assert_storage_omits(&[path]);
}

#[test]
fn a_late_answer_starts_one_turn_in_the_requesting_thread_and_keeps_only_a_public_receipt() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.wake();
    assert_eq!(
        s.send(json!({"op":"decisions","version":1}))["decisions"][0]["reason"],
        "private-input"
    );
    assert_eq!(
        s.send(json!({"op":"remote-status"}))["prompts"][&s.thread][0]["secret"],
        event["secret"]
    );
    assert_eq!(s.submit(&event, json!({}))["code"], "invalid-answer");
    s.fill(&event);
    let path = s.follow_up(&event, 2);
    assert!(s.steers().is_empty());
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
    let reader = File::open(&path).unwrap();
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&path, reader);
}

#[test]
fn a_rejected_private_follow_up_does_not_leave_a_provided_receipt() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.fill(&event);
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed(
            crowbar_lever::harness::Failure::from("The harness refused the prompt.").refused_prompt(),
        ),
    });
    let effects = s.service.on_harness_readable(&mut s.log);
    s.service.on_wake(&mut s.log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|broadcast| broadcast.message["event"] == "request")
    );
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "undelivered");
    s.check_request_storage();
}

#[test]
fn a_card_still_open_in_a_later_turn_absorbs_retries_by_id_or_by_form() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.person_message(2);
    for key in [Some("sign-in"), Some("different"), None] {
        let mut call = s.call.clone();
        call["arguments"]["timeoutMs"] = json!(1000);
        call["arguments"]["reason"] = json!("Try to sign in again");
        if let Some(key) = key {
            call["arguments"]["clientRequestId"] = json!(key);
        } else {
            call["arguments"].as_object_mut().unwrap().remove("clientRequestId");
        }
        let again = s.service.handle_request(4, false, true, &call, &mut s.log);
        assert_pending(&again.reply.unwrap(), &event);
        assert!(again.broadcasts.is_empty());
    }
    assert_eq!(
        s.send(json!({"op":"decisions","version":1}))["decisions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    s.fill(&event);
    assert_eq!(s.steers().len(), 1);
}

#[test]
fn stopping_the_current_turn_closes_an_earlier_card_as_stopped() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.person_message(2);
    let reply = s.send(json!({"op":"stop","thread":s.thread,"turn":2}));
    assert_ne!(reply["reply"], "error", "{reply}");
    s.wake();
    let resumed = s.resume();
    let request = &resumed["turns"][0]["requests"][0];
    assert_eq!(request["answer"], "stopped");
    assert!(request.get("secret").is_none());
    assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["code"], "no-request");
}

#[test]
fn a_declined_deferred_card_stays_declined_on_a_retry_in_the_same_turn() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    assert_eq!(s.submit(&event, Value::Null)["reply"], "ok");
    let out = s.service.handle_request(4, false, true, &s.call, &mut s.log);
    assert!(out.broadcasts.is_empty());
    let reply = out.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("declined"));
}

#[test]
fn the_same_request_id_can_name_a_different_form_on_a_later_turn() {
    let mut s = Session::new("ask-first");
    let first = s.deferred();
    s.finish();
    s.person_message(2);
    s.call["arguments"]["label"] = json!("Pairing code");
    s.call["arguments"]["url"] = json!("https://example.org/pair");
    let second = s.ask();
    assert_ne!(first["request"], second["request"]);
    assert_eq!(second["title"], "Pairing code");
    assert_eq!(s.submit(&first, Value::Null)["reply"], "ok");
    assert_eq!(s.submit(&second, Value::Null)["reply"], "ok");
}

#[test]
fn a_restart_reports_a_late_submission_that_never_reached_the_agent() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.handle.set_decline_steer(true);
    s.fill(&event);
    drop(s.service);
    (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
    s.service.set_secret_runtime_dir_for_test(s.runtime.0.clone());
    let context = s.person_message(2);
    assert!(context.contains(event["request"].as_str().unwrap()));
    assert!(context.contains("restarted"));
    assert!(!context.contains("/secrets/"));
    assert!(!context.contains(SAMPLE));
    s.check_request_storage();
}

#[test]
fn a_submission_at_the_bridge_deadline_detaches_before_delivery_even_without_a_timer_wake() {
    let mut s = Session::new("ask-first");
    s.call["arguments"]["timeoutMs"] = json!(300000);
    let event = s.ask();
    s.service.age_confirmations_for_test(Duration::from_secs(201));
    assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["reply"], "ok");
    let replies = s.service.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_pending(&replies[0].message, &event);
    s.wake();
    let steers = s.steers();
    assert_eq!(steers.len(), 1);
    s.private_file(&steers[0].1, &event);
}

#[test]
fn only_an_explicitly_refused_or_unsupported_steer_starts_a_follow_up_after_work() {
    for outcome in ["taken", "uncertain", "refused", "unsupported"] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.handle.set_decline_steer(outcome == "unsupported");
        s.fill(&event);
        let steers = s.steers();
        if outcome == "unsupported" {
            assert!(steers.is_empty());
        } else {
            assert_eq!(steers.len(), 1);
            let steer = steers[0].0;
            s.private_file(&steers[0].1, &event);
            s.handle.push_event(match outcome {
                "taken" => HarnessEvent::SteerAnswered { steer, taken: Ok(()) },
                "refused" => HarnessEvent::SteerAnswered {
                    steer,
                    taken: Err("The turn ended.".into()),
                },
                _ => HarnessEvent::SteerUncertain { steer },
            });
            s.service.on_harness_readable(&mut s.log);
            s.wake();
            assert_eq!(s.steers().len(), 1);
        }
        assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
        s.finish();
        s.wake();
        if matches!(outcome, "refused" | "unsupported") {
            s.follow_up(&event, 2);
        } else {
            assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
        }
        s.check_request_storage();
    }
}

#[test]
fn each_closure_is_reported_once_on_the_next_prompt_without_starting_work() {
    for (action, reason) in [
        ("decline", "declined"),
        ("stop", "stopped"),
        ("stop-all", "stopped"),
        ("archive", "archived"),
        ("expire", "timed_out"),
        ("late", "timed_out"),
        ("shutdown", "restarted"),
        ("crash", "restarted"),
        ("unavailable", "unavailable"),
    ] {
        let mut s = Session::new("ask-first");
        let event = s.deferred();
        s.finish();
        match action {
            "decline" => assert_eq!(s.submit(&event, Value::Null)["reply"], "ok"),
            "shutdown" | "crash" => {
                if action == "shutdown" {
                    s.service.shutdown(&mut s.log).unwrap();
                } else {
                    drop(s.service);
                }
                (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
                s.service.set_secret_runtime_dir_for_test(s.runtime.0.clone());
            }
            "expire" | "late" => {
                s.service.age_confirmations_for_test(Duration::from_secs(3400));
                if action == "late" {
                    assert_eq!(s.submit(&event, json!({"secret":SAMPLE}))["code"], "no-request");
                }
            }
            "unavailable" => {
                fs::write(s.runtime.0.join("crowbar-lever"), b"unavailable").unwrap();
                assert_eq!(s.submit(&event, json!({"secret":SAMPLE}))["code"], "storage-error");
            }
            _ => {
                let reply = s.send(json!({"op":action,"thread":s.thread}));
                assert_ne!(reply["reply"], "error", "{reply}");
                if action == "archive" {
                    s.send(json!({"op":"archive","thread":s.thread,"archived":false}));
                }
            }
        }
        s.wake();
        let resumed = s.resume();
        let receipt = &resumed["turns"][0]["requests"][0];
        assert_eq!(receipt["answer"], reason, "{action}");
        assert!(receipt.get("secret").is_none());
        assert_eq!(resumed["turns"].as_array().unwrap().len(), 1);
        assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["code"], "no-request");
        assert!(!s.runtime.0.join("crowbar-lever/secrets").exists());
        let context = s.person_message(2);
        assert!(context.contains(&format!(r#""outcome":"{reason}""#)), "{action}");
        assert!(context.contains(event["request"].as_str().unwrap()));
        assert!(!context.contains("https://example.org/login"));
        finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
        assert!(!s.person_message(3).contains("private requests"));
        s.check_request_storage();
    }
}

#[test]
fn independent_cards_keep_their_own_outcomes_until_the_next_prompt_even_across_a_restart() {
    let mut s = Session::new("ask-first");
    let first = s.deferred();
    s.call["arguments"]["clientRequestId"] = json!("second");
    s.call["arguments"]["label"] = json!("Pairing code");
    let second = s.deferred();
    assert_ne!(first["request"], second["request"]);
    s.finish();
    assert_eq!(s.submit(&first, Value::Null)["reply"], "ok");
    s.service.shutdown(&mut s.log).unwrap();
    (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
    let context = s.person_message(2);
    let outcomes: Value = context
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok().filter(Value::is_array))
        .unwrap();
    assert_eq!(outcomes.as_array().unwrap().len(), 2);
    for (event, expected) in [(first, "declined"), (second, "restarted")] {
        assert!(outcomes.as_array().unwrap().iter().any(|item| {
            item["request"] == event["request"] && item["outcome"] == expected && item["label"] == event["title"]
        }));
    }
    finish_turn(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
    assert!(!s.person_message(3).contains("private requests"));
    s.check_request_storage();
}

#[test]
fn restarting_while_the_call_is_still_waiting_also_names_the_reason() {
    for crash in [true, false] {
        let mut s = Session::new("ask-first");
        s.ask();
        if crash {
            drop(s.service);
        } else {
            s.service.shutdown(&mut s.log).unwrap();
        }
        (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "restarted");
        assert!(s.person_message(2).contains(r#""outcome":"restarted""#));
    }
}

#[test]
fn deletion_withdraws_the_card_before_the_harness_deletes_the_session() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    let request = json!({"op":"delete","thread":s.thread});
    let out = s.service.handle_request(4, true, false, &request, &mut s.log);
    assert!(out.reply.is_none(), "{:?}", out.reply);
    assert!(out.broadcasts.iter().any(|event| event.message["answer"] == "deleted"));
    assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["code"], "no-request");
    s.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: s.thread.clone(),
        result: Ok(()),
    });
    s.service.on_harness_readable(&mut s.log);
    s.wake();
    assert_eq!(s.resume()["code"], "no-thread");
    assert!(!s.runtime.0.join("crowbar-lever/secrets").exists());
}

#[test]
fn a_thread_that_survives_a_delete_attempt_learns_why_its_card_closed() {
    let mut s = Session::new("ask-first");
    s.deferred();
    s.finish();
    let request = json!({"op":"delete","thread":s.thread});
    let out = s.service.handle_request(4, true, false, &request, &mut s.log);
    assert!(out.reply.is_none());
    s.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: s.thread.clone(),
        result: Err("Could not delete the session.".into()),
    });
    s.service.on_harness_readable(&mut s.log);
    s.wake();
    assert!(s.person_message(2).contains(r#""outcome":"deleted""#));
    s.check_request_storage();
}

#[test]
fn a_late_answer_cannot_go_to_a_different_model() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.finish();
    s.handle.push_event(HarnessEvent::ModelSet {
        thread_id: s.thread.clone(),
        turn: None,
        model: "example/second".into(),
        catalog: None,
    });
    s.service.on_harness_readable(&mut s.log);
    assert!(s.resume()["turns"][0]["requests"][0].get("secret").is_none());
    assert_eq!(s.submit(&event, json!({"secret": SAMPLE}))["code"], "no-request");
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "model_changed");
    assert!(!s.runtime.0.join("crowbar-lever/secrets").exists());
    assert!(s.person_message(2).contains(r#""outcome":"model_changed""#));
    let fresh = s.ask();
    assert_ne!(fresh["request"], event["request"]);
}

#[test]
fn finishing_the_turn_after_the_deadline_cannot_withdraw_the_card_before_the_timer_wakes() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    s.service.age_confirmations_for_test(Duration::from_secs(181));
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let mut replies = s.service.on_harness_readable(&mut s.log).replies;
    replies.extend(s.service.take_peer_replies());
    assert_eq!(replies.len(), 1);
    assert_pending(&replies[0].message, &event);
    s.service.on_peer_gone(2);
    s.wake();
    s.fill(&event);
    s.follow_up(&event, 2);
}

#[test]
fn a_bridge_disconnecting_after_its_deadline_cannot_withdraw_the_card_before_the_timer_wakes() {
    let mut s = Session::new("ask-first");
    let event = s.ask();
    s.service.age_confirmations_for_test(Duration::from_secs(181));
    s.service.on_peer_gone(2);
    s.wake();
    s.finish();
    s.fill(&event);
    s.follow_up(&event, 2);
}

#[test]
fn losing_the_harness_during_a_steer_does_not_resend_the_paths() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.fill(&event);
    assert_eq!(s.steers().len(), 1);
    s.handle.mark_exited(&s.thread);
    s.handle.close_input(&s.thread);
    s.wake();
    s.wake();
    let resumed = s.resume();
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 1);
    assert!(resumed["turns"][0]["notes"].to_string().contains("couldn’t confirm"));
    assert_eq!(s.steers().len(), 1);
    s.check_request_storage();
}

#[test]
fn a_native_helpers_card_can_be_answered_after_the_helper_and_its_turn_finish() {
    let mut s = Session::new("ask-first");
    s.handle.register_subagent("helper", None);
    let thread = s.thread.clone();
    let helper = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Helper".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    };
    s.handle.push_event(helper("working"));
    s.service.on_harness_readable(&mut s.log);
    s.call["meta_session"] = json!("helper");
    let event = s.deferred();
    assert!(event["subagent"].is_string());
    s.handle.push_event(helper("done"));
    s.service.on_harness_readable(&mut s.log);
    s.finish();
    s.fill(&event);
    s.follow_up(&event, 2);
}

#[test]
fn stop_after_a_late_submission_erases_the_files_and_cancels_the_queued_follow_up() {
    let mut s = Session::new("ask-first");
    let event = s.deferred();
    s.handle.set_decline_steer(true);
    s.fill(&event);
    let directory = s.runtime.0.join("crowbar-lever/secrets").join(&s.thread);
    let path = fs::read_dir(directory).unwrap().next().unwrap().unwrap().path();
    let reader = File::open(&path).unwrap();
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&path, reader);
    s.finish();
    s.wake();
    assert!(s.steers().is_empty());
    assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
    s.check_request_storage();
}
