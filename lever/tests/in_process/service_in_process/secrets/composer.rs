mod lifetime;

use super::*;

const KEY: &str = "EXAMPLE_KEY";

fn attachment() -> Value {
    json!({KEY:SAMPLE})
}

fn check_file(s: &Session, message: &str) -> PathBuf {
    assert!(message.contains(KEY));
    assert!(!message.contains(SAMPLE));
    let folder = s.runtime.0.join("crowbar-lever/secrets").join(&s.thread);
    let mut files = fs::read_dir(folder).unwrap();
    let path = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    check_path(&s.runtime.0, &s.thread, &path, SAMPLE);
    assert!(message.contains(path.to_str().unwrap()));
    path
}

#[test]
fn the_first_private_file_reaches_a_session_that_reports_its_model() {
    let s = Session::start_with_model("ask-first", attachment(), Some("acme/a"));
    let message = s.handle.take_calls().into_iter().find_map(|call| match call {
        RecordedCall::SendPrompt { text, .. } => Some(text),
        _ => None,
    });
    check_file(&s, &message.expect("first prompt"));
    s.check_storage();
}

#[test]
fn a_failed_prompt_keeps_its_attached_value_out_of_the_failure_and_the_record() {
    let mut s = Session::start("ask-first", attachment());
    s.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: s.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed(format!("Unable to use {SAMPLE}").into()),
    });
    let events = s.service.on_harness_readable(&mut s.log);
    assert!(events.broadcasts.iter().any(|event| event.message["event"] == "failed"));
    for event in &events.broadcasts {
        assert_private(&event.message);
    }
    let resumed = s.resume();
    assert_eq!(resumed["turns"][0]["state"], "failed");
    assert_private(&resumed);
    s.check_storage();
}

#[test]
fn a_first_message_keeps_only_the_name_and_path_and_redacts_even_after_stop() {
    let mut s = Session::start("ask-first", attachment());
    let resumed = s.resume();
    assert_private(&resumed);
    let message = resumed["turns"][0]["message"].as_str().unwrap();
    assert!(message.starts_with("Connect to the service"));
    let file = check_file(&s, message);
    assert!(
        s.handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt {text, ..} if text == message))
    );
    assert_private(&drawer_list(&mut s.service, &mut s.log));
    let reader = File::open(&file).unwrap();
    s.handle.push_event(HarnessEvent::TextChunk {
        thread_id: s.thread.clone(),
        text: format!("Received {}", &SAMPLE[..5]),
    });
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&file, reader);
    s.handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: SAMPLE[5..].into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: s.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    let resumed = s.resume();
    assert_private(&resumed);
    assert_eq!(resumed["turns"][0]["answer"], "Received [redacted]");
    s.check_storage();
}

#[test]
fn a_private_followup_reaches_steer_and_queue_once_and_can_be_taken_back() {
    for delivery in ["steer", "queue", "take back"] {
        let mut s = Session::new("ask-first");
        s.handle.set_decline_steer(delivery != "steer");
        s.handle.take_calls();
        let send = json!({"op":"send", "thread":s.thread, "text":"", "secrets":attachment()});
        let out = s.service.handle_request(3, false, false, &send, &mut s.log);
        let receipt = out.reply.unwrap();
        assert_private(&receipt);
        assert_eq!(receipt["reply"], "queued");
        for event in &out.broadcasts {
            assert_private(&event.message);
        }
        let event = &out
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "queued")
            .unwrap()
            .message;
        let message = event["text"].as_str().unwrap();
        let file = check_file(&s, message);
        let reader = File::open(&file).unwrap();
        match delivery {
            "steer" => {
                let steer = s
                    .handle
                    .take_calls()
                    .into_iter()
                    .find_map(|call| match call {
                        RecordedCall::Steer { steer, text, .. } if text == message => Some(steer),
                        _ => None,
                    })
                    .unwrap();
                s.handle
                    .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
                let events = s.service.on_harness_readable(&mut s.log);
                assert!(events.broadcasts.iter().any(|b| b.message["event"] == "steered"));
                assert!(file.exists());
            }
            "queue" => {
                s.finish();
                assert!(file.exists());
                assert_eq!(s.resume()["turns"][1]["message"], message);
            }
            _ => {
                let result = s.send(json!({"op":"unqueue","thread":s.thread,"queued":receipt["queued"]}));
                assert_eq!(result["reply"], "ok");
                assert!(!file.exists());
            }
        }
        assert_private(&s.resume());
        s.send(json!({"op":"stop-all"}));
        assert_erased(&file, reader);
        s.check_storage();
    }
}

#[test]
fn private_attachments_refuse_bad_fields_text_copies_and_thread_callers_without_writing_files() {
    let mut s = Session::new("ask-first");
    let mut send = json!({"op":"send","thread":s.thread,"text":"Check","secrets":attachment()});
    let refused = s.service.handle_thread_request(4, true, &s.thread, &send, &mut s.log);
    assert_eq!(refused.reply.unwrap()["code"], "unauthorized");
    for fields in [
        json!({"":"example"}),
        json!({"bad\nname":SAMPLE}),
        json!({"key":""}),
        json!({"key":"one\ntwo"}),
        json!({"key":"x".repeat(8193)}),
        json!({SAMPLE:SAMPLE}),
        json!({"key":"Check"}),
        json!({"a":"1","b":"2","c":"3","d":"4","e":"5","f":"6","g":"7","h":"8","i":"9"}),
    ] {
        send["secrets"] = fields;
        let refused = s.send(send.clone());
        assert_private(&refused);
        assert_eq!(refused["reply"], "error");
    }
    assert_eq!(fs::read_dir(&s.runtime.0).unwrap().count(), 0);
    assert_private(&s.resume());
    s.check_storage();
}

#[test]
fn the_shared_clipboard_and_selection_cannot_repeat_an_attached_value_in_the_prompt() {
    for selection in [false, true] {
        let dir = TempDir::new();
        let runtime = TempDir::mounted();
        fs::set_permissions(&runtime.0, fs::Permissions::from_mode(0o700)).unwrap();
        let fulcrum = FakeShareFulcrum::start(&dir.0);
        let payload = |kind: &str, value: &str| {
            json!({
                "reply":kind,"empty":false,"mime":"text/plain","text":value,"bytes":value.len(),"truncated":false
            })
        };
        let pasted = format!("KEY={SAMPLE}");
        fulcrum.set_clipboard(payload("clipboard", if selection { "note" } else { &pasted }));
        fulcrum.set_selection(payload("selection", if selection { &pasted } else { "note" }));
        fulcrum.grant("pending:example", "once");
        let (mut service, handle, mut log, _) =
            build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
        service.set_secret_runtime_dir_for_test(runtime.0.clone());
        let request = json!({
            "op":"send","mode":"ask-first","text":"Check","secrets":attachment(),
            "shares":[{"kind":"clipboard","scope":"once","share_thread":"pending:example"}]
        });
        let out = service.handle_request(1, false, false, &request, &mut log);
        let reply = out.reply.unwrap();
        assert_private(&reply);
        assert_eq!(reply["code"], "refused");
        assert!(
            handle
                .calls()
                .iter()
                .all(|call| !matches!(call, RecordedCall::SendPrompt { .. }))
        );
        assert_eq!(fs::read_dir(&runtime.0).unwrap().count(), 0);
    }
}

#[test]
fn private_files_are_all_or_nothing_when_access_the_runtime_or_the_journal_refuses_a_send() {
    for condition in ["plan", "runtime", "turns", "queued"] {
        let mut s = Session::new(if condition == "plan" { "plan" } else { "ask-first" });
        if condition != "queued" {
            s.finish();
        }
        s.handle.take_calls();
        if condition == "runtime" {
            fs::write(s.runtime.0.join("crowbar-lever"), b"unavailable").unwrap();
        } else if condition != "plan" {
            let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
            db.execute_batch(&format!(
                "CREATE TRIGGER full BEFORE INSERT ON {condition} BEGIN SELECT RAISE(ABORT,'full'); END;"
            ))
            .unwrap();
        }
        let out = s.send(json!({"op":"send","thread":s.thread,"text":"Use both","secrets":{KEY:SAMPLE,"Other":LOGIN}}));
        assert_eq!(out["reply"], "error", "{condition}");
        assert_private(&out);
        assert!(
            s.handle
                .calls()
                .iter()
                .all(|call| !matches!(call, RecordedCall::SendPrompt { .. } | RecordedCall::Steer { .. }))
        );
        let folder = s.runtime.0.join("crowbar-lever/secrets").join(&s.thread);
        assert!(!folder.exists() || fs::read_dir(folder).unwrap().next().is_none());
        assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
        s.check_storage();
    }
}

#[test]
fn completed_messages_leave_files_available_until_archive_or_delete() {
    for delete in [false, true] {
        let mut s = Session::start("ask-first", attachment());
        let resumed = s.resume();
        let file = check_file(&s, resumed["turns"][0]["message"].as_str().unwrap());
        let reader = File::open(&file).unwrap();
        s.finish();
        assert!(file.exists());
        if delete {
            let request = json!({"op":"delete","thread":s.thread});
            assert!(
                s.service
                    .handle_request(4, true, false, &request, &mut s.log)
                    .reply
                    .is_none()
            );
            s.handle.push_event(HarnessEvent::SessionDeleted {
                thread_id: s.thread.clone(),
                result: Ok(()),
            });
            s.service.on_harness_readable(&mut s.log);
        } else {
            assert_eq!(s.send(json!({"op":"archive","thread":s.thread}))["reply"], "archived");
        }
        assert_erased(&file, reader);
        s.check_storage();
    }
}

#[test]
fn a_harness_cannot_return_an_attached_value_as_a_title() {
    let mut s = Session::start("ask-first", attachment());
    let refused = s.send(json!({"op":"rename","thread":s.thread,"title":format!("Service {SAMPLE}")}));
    assert_eq!(refused["reply"], "thread-refused");
    assert_eq!(refused["code"], "refused");
    assert_eq!(refused["thread"], s.thread);
    assert_private(&refused);
    s.handle.push_event(HarnessEvent::TitleUpdated {
        thread_id: s.thread.clone(),
        title: format!("Service {SAMPLE}"),
    });
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    assert_private(&s.resume());
    assert_private(&drawer_list(&mut s.service, &mut s.log));
    s.check_storage();
}

#[test]
fn a_harness_cannot_suggest_an_attached_value_as_the_next_message() {
    let mut s = Session::start("ask-first", attachment());
    s.finish();
    for text in ["Check setup".to_owned(), format!("Try {SAMPLE}")] {
        s.handle.push_event(HarnessEvent::PromptSuggestion {
            session_id: "main".into(),
            turn: 1,
            text: Some(text.clone()),
        });
        let events = s.service.on_harness_readable(&mut s.log);
        if text == "Check setup" {
            assert!(events.broadcasts.iter().any(|b| b.message["text"] == text));
        }
        for event in events.broadcasts {
            assert_private(&event.message);
        }
        assert_private(&s.resume());
    }
    s.check_storage();
}

#[test]
fn a_refused_session_deletion_keeps_the_private_value_out_of_the_reply() {
    let mut s = Session::start("ask-first", attachment());
    s.finish();
    let request = json!({"op":"delete","thread":s.thread});
    let outcome = s.service.handle_request(4, true, false, &request, &mut s.log);
    assert!(outcome.reply.is_none());
    s.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: s.thread.clone(),
        result: Err(format!("Could not delete {SAMPLE}")),
    });
    let events = s.service.on_harness_readable(&mut s.log);
    assert_eq!(events.replies.len(), 1);
    let reply = &events.replies[0].message;
    assert_private(reply);
    assert_eq!(reply["message"], "Could not delete [redacted]");
    assert_private(&s.resume());
    s.check_storage();
}

#[test]
fn document_names_paths_and_image_labels_must_keep_attached_values_private() {
    let mut s = Session::new("ask-first");
    s.finish();
    let path = s.dir.0.join("notes.txt");
    let private = s.dir.0.join(format!("{SAMPLE}.txt"));
    for file in [&path, &private] {
        fs::write(file, "public").unwrap();
    }
    let image = json!({"label":format!("Image {SAMPLE}"),"mime_type":"image/png","data_base64":diagram_png()});
    for (field, item) in [
        ("documents", json!({"path":path,"name":format!("{SAMPLE}.txt")})),
        ("documents", json!({"path":private})),
        ("images", image),
    ] {
        let mut send = json!({"op":"send","thread":s.thread,"text":"Read it","secrets":attachment()});
        send[field] = json!([item]);
        let reply = s.send(send);
        assert_private(&reply);
        assert_eq!(reply["code"], "invalid-request", "{field}: {reply}");
        assert!(reply["message"].as_str().unwrap().contains("secret"));
    }
    assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read_dir(&s.runtime.0).unwrap().count(), 0);
    s.check_storage();
}

#[test]
fn cleaned_attachment_names_cannot_contain_a_private_value() {
    let mut s = Session::new("ask-first");
    s.finish();
    let path = s.dir.0.join("notes.txt");
    fs::write(&path, "public").unwrap();
    for (field, item) in [
        ("documents", json!({"path":path,"name":"example-\\field-α.txt"})),
        (
            "images",
            json!({"label":"example-\tfield-α","mime_type":"image/png","data_base64":diagram_png()}),
        ),
    ] {
        let mut send = json!({"op":"send","thread":s.thread,"text":"Read it","secrets":attachment()});
        send[field] = json!([item]);
        let reply = s.send(send);
        assert_eq!(reply["code"], "invalid-request", "{field}: {reply}");
        assert!(reply["message"].as_str().unwrap().contains("secret"));
    }
    assert_eq!(s.resume()["turns"].as_array().unwrap().len(), 1);
    s.check_storage();
}

#[test]
fn paired_privacy_survives_a_private_file_being_erased() {
    let mut s = Session::start("ask-first", attachment());
    let resumed = s.resume();
    check_file(&s, resumed["turns"][0]["message"].as_str().unwrap());
    s.finish();
    s.service.shutdown(&mut s.log).unwrap();
    crate::service_in_process::paired_privacy::check_after_restart(&s.dir, &s.thread);
}
