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

    fn prepare_private_prompt(&mut self) -> (Value, PathBuf) {
        let request = self.deferred();
        self.handle.report_own_turns();
        self.handle.set_session_mode("main", "plan");
        self.finish();
        self.fill(&request);
        assert!(self.handle.calls().iter().any(|call| matches!(call,
            RecordedCall::SetSessionMode { turn: Some(2), mode, .. } if mode == "ask-first")));
        assert_eq!(self.resume()["turns"][0]["requests"][0]["answer"], "submitted");
        (request, self.only_file())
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
            s.handle.push_events([
                HarnessEvent::TurnBound {
                    thread_id: s.thread.clone(),
                    turn: 2,
                    reference: "unmatched-report".into(),
                },
                HarnessEvent::TextChunk {
                    thread_id: s.thread.clone(),
                    text: "Back.".into(),
                },
            ]);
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
fn a_resumed_session_waits_for_commands_before_sending_private_outcomes() {
    let mut s = Session::new("ask-first");
    let request = s.deferred();
    s.finish();
    s.service.shutdown(&mut s.log).unwrap();
    (s.service, s.handle, s.log, _) = build_service(&s.dir, full_capabilities(), None);
    let message = "Please run /review src/main.rs";
    let reply = s.send(json!({"op":"send","thread":s.thread,"text":message}));
    assert_eq!(reply["turn"], 2);
    let model = s.resume()["model"].as_str().map(str::to_owned);
    s.establish_session("main", model);
    s.handle.push_event(HarnessEvent::Commands {
        thread_id: Some(s.thread.clone()),
        commands: vec![HarnessCommand {
            kind: Default::default(),
            name: "review".into(),
            description: "Review".into(),
            hint: None,
        }],
    });
    s.service.on_harness_readable(&mut s.log);
    wait_for_project_prompt(&mut s.service, &s.handle, &mut s.log, &s.thread, 2);
    assert!(s.handle.calls().iter().any(|call| matches!(call,
        RecordedCall::SendPrompt { turn: 2, text, context: None, .. } if text == message)));
    s.finish_prompt(2, TurnOutcome::Done);
    let context = s.person_message(3);
    assert!(context.contains("restarted"));
    assert!(context.contains(request["request"].as_str().unwrap()));
    s.finish_prompt(3, TurnOutcome::Done);
    assert!(!s.person_message(4).contains("private requests"));
    s.check_request_storage();
}

#[test]
fn advertised_commands_defer_private_outcomes_until_the_next_ordinary_prompt() {
    let mut s = Session::new("ask-first");
    let request = s.deferred();
    s.finish();
    assert_eq!(s.submit(&request, Value::Null)["reply"], "ok");
    s.handle.push_event(HarnessEvent::Commands {
        thread_id: Some(s.thread.clone()),
        commands: vec![HarnessCommand {
            kind: Default::default(),
            name: "review".into(),
            description: "Review".into(),
            hint: None,
        }],
    });
    s.service.on_harness_readable(&mut s.log);
    for (turn, message) in [
        (2, "Please run /review src/main.rs"),
        (3, "/review src/main.rs\nCheck the tests."),
    ] {
        let reply = s.send(json!({"op":"send","thread":s.thread,"text":message}));
        assert_eq!(reply["turn"], turn);
        assert!(s.prompt(turn).is_empty());
        assert!(s.handle.calls().iter().any(|call| matches!(call,
            RecordedCall::SendPrompt { turn: sent, text, context: None, .. } if *sent == turn && text == message)));
        s.finish_prompt(turn, TurnOutcome::Done);
    }
    let message = "/review in the quoted text";
    let reply = s.send(json!({"op":"send","thread":s.thread,"text":message,"has_quotes":true}));
    assert_eq!(reply["turn"], 4);
    let context = s.prompt(4);
    assert!(context.contains(request["request"].as_str().unwrap()));
    assert!(context.contains("declined"));
    s.finish_prompt(4, TurnOutcome::Done);
    assert!(!s.person_message(5).contains(request["request"].as_str().unwrap()));
    s.check_request_storage();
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
        if matches!(event, "accepted" | "done") {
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

#[test]
fn stopping_an_unsent_private_prompt_behind_a_report_spares_the_report() {
    let mut s = Session::new("ask-first");
    let (request, path) = s.prepare_private_prompt();
    let reader = File::open(&path).unwrap();
    s.handle.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: s.thread.clone(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn: 1,
            reference: "report-1".into(),
        },
    });
    s.service.on_harness_readable(&mut s.log);
    let history = s.resume();
    assert_eq!(history["turns"][2]["origin"], "harness");
    assert_eq!(history["turns"][0]["requests"][0]["answer"], "submitted");
    assert_eq!(s.send(json!({"op":"stop","thread":s.thread,"turn":2}))["reply"], "ok");
    let history = s.resume();
    assert_eq!(history["turns"][2]["state"], "working");
    assert_eq!(history["turns"][1]["state"], "stopped");
    assert_eq!(history["turns"][0]["requests"][0]["answer"], "stopped");
    assert_erased(&path, reader);
    s.handle.set_session_mode("main", "ask-first");
    s.handle.push_events([
        HarnessEvent::ModeSet {
            thread_id: s.thread.clone(),
            turn: Some(2),
        },
        HarnessEvent::OwnTurnFinished {
            thread_id: s.thread.clone(),
            outcome: TurnOutcome::Done,
        },
    ]);
    s.service.on_harness_readable(&mut s.log);
    s.wake();
    assert_eq!(s.resume()["turns"][2]["state"], "done");
    assert!(
        !s.handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, .. }))
    );
    s.later_result(&request, 4, "stopped");
}

#[test]
fn archiving_a_thread_or_its_project_retires_private_input_before_interrupting_work() {
    for project in [false, true] {
        for stage in ["starting", "dispatched", "steering", "live", "accepted"] {
            let mut s = Session::new("ask-first");
            let path = match stage {
                "live" => s.supply(),
                "starting" => s.prepare_private_prompt().1,
                "steering" => {
                    let request = s.deferred();
                    s.fill(&request);
                    assert_eq!(s.steers().len(), 1);
                    s.only_file()
                }
                _ => {
                    let (_, path) = s.dispatch_private_prompt();
                    if stage == "accepted" {
                        s.handle.push_event(HarnessEvent::PromptAccepted {
                            thread_id: s.thread.clone(),
                            turn: 2,
                        });
                        s.service.on_harness_readable(&mut s.log);
                    }
                    path
                }
            };
            let reader = File::open(&path).unwrap();
            if project {
                let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
                db.execute_batch(
                    "INSERT INTO projects(id,name) VALUES ('p-one','One');
                     INSERT INTO project_folders(project,path,identity,main) VALUES ('p-one','/one','one',1);
                     UPDATE threads SET project_id='p-one',project_state='chosen';",
                )
                .unwrap();
                let preview = s.send(json!({"op":"preview-project-archive","project":"p-one"}));
                assert_eq!(preview["threads"], 1, "{preview}");
                let reply = s.send(json!({"op":"archive-project","project":"p-one","revision":preview["revision"]}));
                assert_eq!(reply["reply"], "project-archived", "{reply}");
            } else {
                assert_eq!(s.send(json!({"op":"archive","thread":s.thread}))["reply"], "archived");
            }
            assert_erased(&path, reader);
            let history = s.resume();
            let expected = match stage {
                "live" | "accepted" => "provided",
                "starting" => "archived",
                _ => "uncertain",
            };
            assert_eq!(
                history["turns"][0]["requests"][0]["answer"], expected,
                "{project} {stage}"
            );
            if expected == "uncertain" {
                let notes = history["turns"][0]["notes"].to_string();
                assert!(
                    notes.contains("Archived") && notes.contains("couldn’t confirm"),
                    "{project} {stage} {notes}"
                );
            }
            s.check_request_storage();
        }
    }
}
