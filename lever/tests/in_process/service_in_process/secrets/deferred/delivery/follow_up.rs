use super::*;

impl Session {
    fn dispatch_private_prompt(&mut self) -> (Value, PathBuf) {
        let event = self.deferred();
        self.finish();
        self.fill(&event);
        let prompt = self.prompt(2);
        let path = self.private_file(&prompt, &event);
        assert_eq!(self.resume()["turns"][0]["requests"][0]["answer"], "delivering");
        (event, path)
    }

    fn finish_prompt(&mut self, turn: u64, outcome: TurnOutcome) {
        self.handle.push_event(HarnessEvent::PromptFinished {
            thread_id: self.thread.clone(),
            turn,
            outcome,
        });
        self.service.on_harness_readable(&mut self.log);
        self.wake();
    }
}

#[test]
fn a_follow_up_can_ask_for_a_correction_as_its_first_tool_call() {
    let mut s = Session::new("ask-first");
    let (event, path) = s.dispatch_private_prompt();
    s.call["arguments"]["clientRequestId"] = json!("correction");
    let result = s.service.handle_request(2, false, true, &s.call, &mut s.log);
    assert!(result.reply.is_none());
    let mut requests = result.broadcasts.iter().filter(|b| b.message["event"] == "request");
    let correction = &requests.next().unwrap().message;
    assert_eq!(correction["state"], "waiting");
    let receipt = &requests.next().unwrap().message;
    assert_eq!(receipt["request"], event["request"]);
    assert_eq!(receipt["answer"], "provided");
    assert!(requests.next().is_none());
    assert_ne!(event["request"], correction["request"]);
    assert_eq!(correction["turn"], 2);
    assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
    assert!(path.is_file());
    assert_eq!(s.answer(correction, Value::Null, "declined")["ok"], false);
    s.check_request_storage();
}

#[test]
fn interrupting_an_unacknowledged_follow_up_erases_the_files_and_reports_uncertainty_once() {
    for action in ["stop", "mode", "model", "exit", "failed", "restart", "shutdown"] {
        let mut s = Session::new("ask-first");
        let (event, path) = s.dispatch_private_prompt();
        let reader = File::open(&path).unwrap();
        match action {
            "restart" | "shutdown" => {
                if action == "shutdown" {
                    s.service.shutdown(&mut s.log).unwrap();
                } else {
                    drop(s.service);
                }
                (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
                s.service.set_secret_runtime_dir_for_test(s.runtime.0.clone());
            }
            "exit" => s.interrupt(),
            "failed" => s.finish_prompt(2, TurnOutcome::Failed("Lost the connection.".into())),
            _ => {
                if action == "stop" {
                    let reply = s.send(json!({"op":"stop","thread":s.thread,"turn":2}));
                    assert_ne!(reply["reply"], "error");
                } else if action == "model" {
                    s.handle.push_event(HarnessEvent::ModelSet {
                        thread_id: s.thread.clone(),
                        turn: None,
                        model: "example/second".into(),
                        catalog: None,
                    });
                    s.service.on_harness_readable(&mut s.log);
                } else {
                    s.report_mode("full-access");
                }
                assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "uncertain", "{action}");
                s.finish_prompt(2, TurnOutcome::Stopped);
            }
        }
        s.wake();
        assert_erased(&path, reader);
        let history = s.resume();
        assert_eq!(history["turns"][0]["requests"][0]["answer"], "uncertain", "{action}");
        assert_eq!(history["turns"].as_array().unwrap().len(), 2);
        if let Some(reason) = match action {
            "stop" => Some("Stopped"),
            "mode" => Some("Access changed"),
            "model" => Some("Model changed"),
            "exit" | "failed" => Some("Interrupted"),
            _ => None,
        } {
            let notes = history["turns"][0]["notes"].to_string();
            assert!(notes.contains(reason) && notes.contains("couldn’t confirm"), "{action}");
        }
        assert!(s.steers().is_empty());
        s.later_result(&event, 3, "uncertain");
    }
}

#[test]
fn once_the_follow_up_runs_a_failure_or_an_access_change_cannot_undo_delivery() {
    for action in ["failure", "exit", "mode", "stop"] {
        let mut s = Session::new("ask-first");
        let (event, path) = s.dispatch_private_prompt();
        s.handle.push_event(HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: "I tried the code.".into(),
        });
        s.service.on_harness_readable(&mut s.log);
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
        match action {
            "failure" => s.finish_prompt(2, TurnOutcome::Failed("An error occurred.".into())),
            "exit" => s.interrupt(),
            "stop" => {
                let reader = File::open(&path).unwrap();
                s.send(json!({"op":"stop","thread":s.thread}));
                assert_erased(&path, reader);
                s.finish_prompt(2, TurnOutcome::Stopped);
            }
            _ => {
                s.report_mode("full-access");
                assert!(path.is_file());
                s.finish_prompt(2, TurnOutcome::Done);
            }
        }
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
        assert!(!s.person_message(3).contains(event["request"].as_str().unwrap()));
        s.check_request_storage();
    }
}

#[test]
fn a_refused_follow_up_keeps_earlier_closures_even_behind_a_report() {
    for source in ["unattributed", "report", "foreground"] {
        let behind_report = source == "report";
        let mut s = Session::new("ask-first");
        let first = s.deferred();
        s.call["arguments"]["clientRequestId"] = json!("second");
        s.call["arguments"]["label"] = json!("Pairing code");
        let second = s.deferred();
        s.finish();
        assert_eq!(s.submit(&first, Value::Null)["reply"], "ok");
        s.fill(&second);
        let prompt = s.prompt(2);
        let path = s.private_file(&prompt, &second);
        let reader = File::open(&path).unwrap();
        assert!(prompt.contains(first["request"].as_str().unwrap()));
        s.handle.report_own_turns();
        if source == "unattributed" {
            s.handle.push_event(HarnessEvent::TextChunk {
                thread_id: s.thread.clone(),
                text: "Back.".into(),
            });
            s.service.on_harness_readable(&mut s.log);
            assert_eq!(s.resume()["turns"][0]["requests"][1]["answer"], "delivering");
        }
        if behind_report {
            s.handle.push_events([
                HarnessEvent::OwnTurnBegan {
                    thread_id: s.thread.clone(),
                    message: String::new(),
                    source: crowbar_lever::harness::OwnTurnSource::Report {
                        turn: 1,
                        reference: "report-1".into(),
                    },
                },
                HarnessEvent::TextChunk {
                    thread_id: s.thread.clone(),
                    text: "The report is ready.".into(),
                },
            ]);
            s.service.on_harness_readable(&mut s.log);
            assert_eq!(s.resume()["turns"][2]["origin"], "harness");
        }
        s.finish_prompt(
            2,
            TurnOutcome::Failed(
                crowbar_lever::harness::Failure::from("The harness refused the prompt.").refused_prompt(),
            ),
        );
        assert_eq!(s.resume()["turns"][0]["requests"][1]["answer"], "undelivered");
        assert_erased(&path, reader);
        if behind_report {
            s.handle.push_event(HarnessEvent::OwnTurnFinished {
                thread_id: s.thread.clone(),
                outcome: TurnOutcome::Done,
            });
            s.service.on_harness_readable(&mut s.log);
        }
        let turn = if behind_report { 4 } else { 3 };
        let prompt = s.person_message(turn);
        assert!(prompt.contains(first["request"].as_str().unwrap()));
        assert!(prompt.contains(second["request"].as_str().unwrap()));
        assert!(prompt.contains("declined") && prompt.contains("undelivered"));
        s.finish_prompt(turn, TurnOutcome::Done);
        assert!(!s.person_message(turn + 1).contains("private requests"));
        s.check_request_storage();
    }
}

#[test]
fn accepting_a_prompt_only_consumes_the_closures_it_included() {
    let mut s = Session::new("ask-first");
    let first = s.deferred();
    s.call["arguments"]["clientRequestId"] = json!("second");
    s.call["arguments"]["label"] = json!("Pairing code");
    let second = s.deferred();
    s.finish();
    assert_eq!(s.submit(&first, Value::Null)["reply"], "ok");
    let context = s.person_message(2);
    assert!(context.contains(first["request"].as_str().unwrap()));
    assert!(!context.contains(second["request"].as_str().unwrap()));
    assert_eq!(s.submit(&second, Value::Null)["reply"], "ok");
    s.handle.push_event(HarnessEvent::TextChunk {
        thread_id: s.thread.clone(),
        text: "Understood.".into(),
    });
    s.service.on_harness_readable(&mut s.log);
    s.interrupt();
    let context = s.person_message(3);
    assert!(!context.contains(first["request"].as_str().unwrap()));
    assert!(context.contains(second["request"].as_str().unwrap()));
    s.check_request_storage();
}

#[test]
fn a_harness_exit_before_a_prompt_is_taken_preserves_its_closures() {
    let mut s = Session::new("ask-first");
    let first = s.deferred();
    s.finish();
    assert_eq!(s.submit(&first, Value::Null)["reply"], "ok");
    assert!(s.person_message(2).contains(first["request"].as_str().unwrap()));
    s.interrupt();
    s.later_result(&first, 3, "declined");
}

#[test]
fn only_the_receiving_prompt_can_acknowledge_delivery_and_does_so_once() {
    for event in ["accepted", "bound", "done", "act"] {
        let mut s = Session::new("ask-first");
        let (request, path) = s.dispatch_private_prompt();
        if event != "act" {
            s.handle.report_own_turns();
        }
        let thread = s.thread.clone();
        s.handle.push_event(HarnessEvent::PromptAccepted {
            thread_id: thread.clone(),
            turn: 1,
        });
        s.service.on_harness_readable(&mut s.log);
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "delivering");
        s.handle.push_event(match event {
            "accepted" => HarnessEvent::PromptAccepted {
                thread_id: thread.clone(),
                turn: 2,
            },
            "bound" => HarnessEvent::TurnBound {
                thread_id: thread.clone(),
                turn: 2,
                reference: "example-prompt".into(),
            },
            "act" => HarnessEvent::Act {
                thread_id: thread.clone(),
                harness_call_id: "pair".into(),
                is_new: true,
                kind: Some("execute".into()),
                title: Some("Pair device".into()),
                state: Some("working".into()),
                detail: None,
            },
            _ => HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 2,
                outcome: TurnOutcome::Done,
            },
        });
        let events = s.service.on_harness_readable(&mut s.log).broadcasts;
        assert_eq!(
            events
                .iter()
                .filter(|b| b.message["request"] == request["request"] && b.message["answer"] == "provided")
                .count(),
            1,
            "{event}"
        );
        s.handle.push_event(HarnessEvent::PromptAccepted {
            thread_id: thread,
            turn: 2,
        });
        let events = s.service.on_harness_readable(&mut s.log).broadcasts;
        assert!(events.iter().all(|b| b.message["request"] != request["request"]));
        assert_eq!(s.resume()["turns"][0]["requests"][0]["answer"], "provided");
        assert!(path.is_file());
        s.check_request_storage();
    }
}
