mod composer;

use super::*;
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

const SAMPLE: &str = "example-field-α";
const LOGIN: &str = "example-person";

struct Session {
    service: Service,
    handle: FakeHarnessHandle,
    log: Log,
    dir: TempDir,
    runtime: TempDir,
    thread: String,
    call: Value,
}

impl Session {
    fn new(mode: &str) -> Self {
        Self::start(mode, json!({}))
    }

    fn start(mode: &str, secrets: Value) -> Self {
        Self::start_with_model(mode, secrets, None)
    }

    fn start_with_model(mode: &str, secrets: Value, current_model: Option<&str>) -> Self {
        let dir = TempDir::new();
        let runtime = PathBuf::from("/dev/shm").join(dir.0.file_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
        let runtime = TempDir(runtime);
        let (mut service, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        service.set_secret_runtime_dir_for_test(runtime.0.clone());
        let sent = service
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","text":"Connect to the service","cwd":dir.0,"mode":mode,"secrets":secrets}),
                &mut log,
            )
            .reply
            .unwrap();
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_harness_start(&mut service, &mut log, &thread);
        handle.set_session_mode("main", mode);
        handle.push_event(HarnessEvent::Initialized);
        service.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: "main".into(),
            afresh: false,
            catalog: None,
            current_model: current_model.map(str::to_owned),
        });
        service.on_harness_readable(&mut log);
        let (auth, session) = mcp_credentials(&handle, &thread);
        let call = json!({"op":"mcp-call", "auth":auth, "session":session, "meta_session":"main",
        "tool":"request_secret", "arguments":{
            "label":"Example sign-in", "reason":"Authenticate with the service",
            "url":"https://example.org/login", "clientRequestId":"sign-in"
        }});
        Self {
            service,
            handle,
            log,
            dir,
            runtime,
            thread,
            call,
        }
    }

    fn ask(&mut self) -> Value {
        let out = self.service.handle_request(2, false, true, &self.call, &mut self.log);
        assert!(out.reply.is_none(), "{:?}", out.reply);
        let mut events = out
            .broadcasts
            .into_iter()
            .filter(|event| event.message["event"] == "request");
        let event = events.next().unwrap().message;
        assert!(events.next().is_none());
        assert_eq!(event["kind"], "request_secret");
        assert_eq!(event["state"], "waiting");
        assert_eq!(event["secret"]["ttl_seconds"], 86400);
        event
    }

    fn send(&mut self, message: Value) -> Value {
        self.service
            .handle_request(1, true, false, &message, &mut self.log)
            .reply
            .unwrap()
    }

    fn answer(&mut self, event: &Value, values: Value, expected: &str) -> Value {
        let message = json!({"op":"answer-secret","thread":self.thread,"request":event["request"],"values":values});
        let out = self.service.handle_request(3, false, false, &message, &mut self.log);
        assert_eq!(out.reply.unwrap()["reply"], "ok");
        let receipt = &out
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        assert_eq!(receipt["answer"], expected);
        assert_eq!(receipt["title"], event["title"]);
        assert!(receipt.get("secret").is_none());
        for broadcast in out.broadcasts {
            assert_private(&broadcast.message);
        }
        let mut replies = self.service.take_peer_replies();
        assert_eq!(replies.len(), 1);
        let reply = replies.pop().unwrap();
        assert_eq!(reply.peer_id, 2);
        assert_private(&reply.message);
        reply.message
    }

    fn resume(&mut self) -> Value {
        self.send(json!({"op":"resume","thread":self.thread}))
    }

    fn supply(&mut self) -> PathBuf {
        let event = self.ask();
        let reply = self.answer(&event, json!({"secret":SAMPLE}), "provided");
        let result: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        let path = PathBuf::from(result["file"].as_str().unwrap());
        check_path(&self.runtime.0, &self.thread, &path, SAMPLE);
        path
    }

    fn finish(&mut self) {
        finish_turn(&mut self.service, &self.handle, &mut self.log, &self.thread, 1);
    }

    fn check_storage(&self) {
        for file in fs::read_dir(&self.dir.0).unwrap().flatten() {
            if file.file_type().unwrap().is_file() {
                let bytes = fs::read(file.path()).unwrap();
                for sample in [
                    SAMPLE,
                    LOGIN,
                    "Authenticate with the service",
                    "https://example.org/login",
                ] {
                    assert!(!bytes.windows(sample.len()).any(|window| window == sample.as_bytes()));
                }
            }
        }
    }
}

fn assert_private(value: &Value) {
    let rendered = value.to_string();
    assert!(!rendered.contains(SAMPLE));
    assert!(!rendered.contains(LOGIN));
}

fn check_path(runtime: &Path, thread: &str, file: &Path, sample: &str) {
    let folder = runtime.join("crowbar-lever/secrets").join(thread);
    assert_eq!(file.parent(), Some(folder.as_path()));
    assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(fs::read(file).unwrap() == sample.as_bytes());
}

fn assert_erased(path: &Path, mut reader: File) {
    assert!(!path.exists());
    let mut contents = Vec::new();
    reader.read_to_end(&mut contents).unwrap();
    assert!(contents == vec![0; SAMPLE.len()]);
}

#[test]
fn a_wait_cannot_keep_private_fields_files_or_shares_in_its_note() {
    for mode in ["full-access", "ask-first"] {
        let mut s = Session::new(mode);
        let path = s.supply();
        s.call["tool"] = json!("set_wait");
        for note in [
            format!("Review {SAMPLE}"),
            format!("Review {}", path.display()),
            "Review <shared-clipboard>\nprivate data\n</shared-clipboard>".into(),
            format!("Review data:image/png;base64,iVBORw0KGgo{}", "A".repeat(64)),
        ] {
            s.call["arguments"] = json!({"on":"time","in_minutes":30,"note":note});
            let out = s.service.handle_request(2, false, true, &s.call, &mut s.log);
            let reply = out.reply.unwrap();
            assert_eq!(reply["ok"], false);
            assert!(reply["text"].as_str().unwrap().contains("note"));
            assert_private(&reply);
            assert!(!reply.to_string().contains(path.to_str().unwrap()));
            assert!(!reply.to_string().contains("private data"));
            assert!(!reply.to_string().contains("iVBORw0KGgo"));
            assert!(out.broadcasts.is_empty());
        }
        s.call["arguments"] = json!({"on":"window_opened","title":SAMPLE});
        let out = s.service.handle_request(2, false, true, &s.call, &mut s.log);
        assert_eq!(out.reply.unwrap()["ok"], false);
        assert!(out.broadcasts.is_empty());
        assert_eq!(s.send(json!({"op":"waits"}))["waits"], json!([]));
        s.check_storage();
    }
}

#[test]
fn private_fields_reach_only_the_requesting_bridge_and_only_the_first_answer_wins() {
    let mut s = Session::new("ask-first");
    s.call["arguments"]["fields"] = json!([
        {"name":"login","label":"Login","secret":false},
        {"name":"pass","label":"Passphrase"},
        {"name":"code","label":"Code","optional":true}
    ]);
    let event = s.ask();
    let request = &event["request"];
    assert_eq!(event["secret"]["fields"][1]["secret"], true);
    assert_eq!(event["secret"]["fields"][0]["secret"], false);
    let decisions = s.send(json!({"op":"decisions","version":1}));
    let row = &drawer_list(&mut s.service, &mut s.log)["threads"][0];
    assert_eq!(row["decisions"], decisions["decisions"]);
    assert_eq!(row["decisions"][0]["reason"], "private-input");
    assert_eq!(row["decisions"][0]["link"]["target"]["id"], *request);
    assert_eq!(row["pending"][0]["title"], "Private input");
    for text in ["Passphrase", "Example sign-in", "example.org", "Authenticate"] {
        assert!(!decisions.to_string().contains(text));
        assert!(!row["pending"].to_string().contains(text));
    }
    assert_eq!(s.resume()["turns"][0]["requests"][0]["secret"], event["secret"]);
    let pending = s.send(json!({"op":"remote-status"}));
    assert_eq!(pending["prompts"][&s.thread][0]["secret"], event["secret"]);
    let again = s.service.handle_request(4, false, true, &s.call, &mut s.log);
    assert_eq!(again.reply.unwrap()["ok"], false);
    assert!(again.broadcasts.is_empty());
    let ordinary = s.send(json!({"op":"answer","thread":s.thread,"request":request,"answer":"yes"}));
    assert_eq!(ordinary["code"], "invalid-answer");
    let decline = json!({"op":"answer-secret","thread":s.thread,"request":request,"values":null});
    let refused = s
        .service
        .handle_thread_request(4, true, &s.thread, &decline, &mut s.log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "unauthorized");
    for values in [
        json!({"login":"one"}),
        json!({"login":"one","pass":"a\nb"}),
        json!({"login":"one","pass":"a\rb"}),
        json!({"login":"one","pass":"a".repeat(8193)}),
        json!({"login":"one","pass":"two","more":"another"}),
    ] {
        let refused = s.send(json!({"op":"answer-secret","thread":s.thread,"request":request,"values":values}));
        assert_eq!(refused["reply"], "error");
    }
    let reply = s.answer(&event, json!({"login":LOGIN,"pass":SAMPLE,"code":""}), "provided");
    assert_eq!(s.send(decline)["code"], "no-request");
    assert_eq!(s.send(json!({"op":"remote-status"}))["prompts"], json!({}));
    assert_eq!(s.send(json!({"op":"decisions","version":1}))["decisions"], json!([]));
    let result: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    let files = &result["files"];
    assert_eq!(files.as_object().unwrap().len(), 2);
    for (field, sample) in [("login", LOGIN), ("pass", SAMPLE)] {
        check_path(
            &s.runtime.0,
            &s.thread,
            Path::new(files[field].as_str().unwrap()),
            sample,
        );
    }
    let replay = s.service.handle_request(5, false, true, &s.call, &mut s.log);
    assert_eq!(replay.reply.unwrap(), reply);
    s.call["arguments"]["reason"] = json!("A different reason");
    assert_eq!(
        s.service
            .handle_request(6, false, true, &s.call, &mut s.log)
            .reply
            .unwrap()["ok"],
        false
    );
    let resumed = s.resume();
    assert_private(&resumed);
    let settled = &resumed["turns"][0]["requests"][0];
    assert_eq!(settled["answer"], "provided");
    assert!(settled.get("secret").is_none());
    s.check_storage();
}

#[test]
fn stopping_erases_files_before_the_harness_stops_but_redacts_until_its_last_chunk() {
    for all in [false, true] {
        let mut s = Session::new("ask-first");
        let file = s.supply();
        let reader = File::open(&file).unwrap();
        s.send(if all {
            json!({"op":"stop-all"})
        } else {
            json!({"op":"stop","thread":s.thread})
        });
        assert_erased(&file, reader);
        s.handle.push_events([
            HarnessEvent::TextChunk {
                thread_id: s.thread.clone(),
                text: SAMPLE.into(),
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
        assert_private(&s.resume());
        s.check_storage();
    }
}

#[test]
fn storage_failure_withdraws_the_prompt_instead_of_asking_for_the_same_input_again() {
    let mut s = Session::new("ask-first");
    let waiting = s.ask();
    fs::write(s.runtime.0.join("crowbar-lever"), b"unavailable").unwrap();
    let out = s.service.handle_request(
        3,
        false,
        false,
        &json!({"op":"answer-secret","thread":s.thread,"request":waiting["request"],"values":{"secret":SAMPLE}}),
        &mut s.log,
    );
    assert_eq!(out.reply.unwrap()["code"], "storage-error");
    assert!(out.broadcasts.iter().any(|event| event.message["state"] == "withdrawn"));
    let reply = s.service.take_peer_replies().pop().unwrap().message;
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("temporary files"));
    let receipt = &s.resume()["turns"][0]["requests"][0];
    assert_eq!(receipt["state"], "withdrawn");
    assert!(receipt.get("secret").is_none() && receipt.get("answer").is_none());
    s.check_storage();
}

#[test]
fn a_wait_request_cannot_record_a_private_file_before_the_bridge_checks_the_note() {
    let mut s = Session::new("ask-first");
    let path = s.supply();
    for (handle, title) in ["crowbar_set_wait", "mcp__crowbar__set_wait"].into_iter().enumerate() {
        let detail = json!({"on":"time","in_minutes":30,"note":format!("Review {}",path.display())});
        s.handle.push_event(HarnessEvent::PermissionRequested {
            thread_id: s.thread.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 19 + handle as u64,
            harness_call_id: format!("wait-{handle}"),
            kind: Some("other".into()),
            title: title.into(),
            detail: Some(detail.to_string()),
            path: None,
            answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
            questions: Vec::new(),
        });
        for event in s.service.on_harness_readable(&mut s.log).broadcasts {
            assert!(!event.message.to_string().contains(path.to_str().unwrap()));
        }
        assert_eq!(s.resume()["turns"][0]["requests"].as_array().unwrap().len(), 1);
    }
    s.check_storage();
}

#[test]
fn a_permission_cannot_ask_for_approval_with_a_credential_in_its_command() {
    let mut s = Session::new("ask-first");
    s.supply();
    s.handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: s.thread.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 9,
        harness_call_id: "command".into(),
        kind: Some("command".into()),
        title: "Run a command".into(),
        detail: Some(format!("printf {SAMPLE}")),
        path: None,
        answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
        questions: Vec::new(),
    });
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    assert_eq!(s.resume()["turns"][0]["requests"].as_array().unwrap().len(), 1);
    s.check_storage();
}

#[test]
fn public_descriptors_are_checked_on_the_decoded_strings() {
    for sample in ["example-\"quoted", "example-\\slash"] {
        let mut s = Session::new("ask-first");
        let event = s.ask();
        s.answer(&event, json!({"secret":sample}), "provided");
        s.call["arguments"]["clientRequestId"] = json!("different");
        for key in ["label", "reason", "placeholder"] {
            let mut call = s.call.clone();
            call["arguments"][key] = json!(format!("Use {sample}"));
            let out = s.service.handle_request(2, false, true, &call, &mut s.log);
            assert!(out.broadcasts.is_empty());
            assert_eq!(out.reply.unwrap()["ok"], false);
        }
        assert_eq!(s.resume()["turns"][0]["requests"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_named_thought_keeps_a_private_prefix_until_it_resumes_or_the_turn_ends() {
    let mut s = Session::new("ask-first");
    s.supply();
    let thought = |text: String| HarnessEvent::ThoughtChunk {
        thread_id: s.thread.clone(),
        harness_thought_id: Some("check".into()),
        text,
    };
    let (prefix, suffix) = SAMPLE.split_at(8);
    s.handle.push_events([
        thought(format!("Checking iV{prefix}")),
        HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: "In progress.".into(),
        },
        HarnessEvent::Act {
            thread_id: s.thread.clone(),
            harness_call_id: "status".into(),
            is_new: true,
            kind: Some("execute".into()),
            title: Some("Check".into()),
            state: Some("done".into()),
            detail: None,
        },
        thought(format!("{suffix} or {prefix}")),
        HarnessEvent::PromptFinished {
            thread_id: s.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let events = s.service.on_harness_readable(&mut s.log).broadcasts;
    let resumed = s.resume();
    let thoughts = resumed["turns"][0]["thoughts"].as_array().unwrap();
    assert_eq!(thoughts.len(), 1);
    let thought = &thoughts[0];
    let broadcast: String = events
        .iter()
        .filter(|event| event.message["event"] == "thought" && event.message["thought"] == thought["thought"])
        .map(|event| event.message["text"].as_str().unwrap())
        .collect();
    let expected = format!("Checking iV[redacted] or {prefix}");
    assert_eq!(broadcast, expected);
    assert_eq!(thought["text"], expected);
    s.check_storage();
}

#[test]
fn private_answers_are_redacted_before_broadcast_and_storage_across_stream_chunks() {
    let mut s = Session::new("ask-first");
    s.supply();
    let id = s.thread.clone();
    let split = &SAMPLE[..5];
    let rest = &SAMPLE[5..];
    s.handle.push_events([
        HarnessEvent::ThoughtChunk {
            thread_id: id.clone(),
            harness_thought_id: None,
            text: split.into(),
        },
        HarnessEvent::ThoughtChunk {
            thread_id: id.clone(),
            harness_thought_id: None,
            text: rest.into(),
        },
        HarnessEvent::Act {
            thread_id: id.clone(),
            harness_call_id: "call".into(),
            is_new: true,
            kind: Some("execute".into()),
            title: Some(format!("Run {SAMPLE}")),
            state: Some("working".into()),
            detail: None,
        },
        HarnessEvent::ActOutput {
            thread_id: id.clone(),
            harness_call_id: "call".into(),
            text: split.into(),
        },
        HarnessEvent::ActOutput {
            thread_id: id.clone(),
            harness_call_id: "call".into(),
            text: rest.into(),
        },
        HarnessEvent::Act {
            thread_id: id.clone(),
            harness_call_id: "call".into(),
            is_new: false,
            kind: None,
            title: None,
            state: Some("done".into()),
            detail: Some(format!("Result {SAMPLE}")),
        },
        HarnessEvent::TextChunk {
            thread_id: id.clone(),
            text: format!("before {split}"),
        },
        HarnessEvent::TextChunk {
            thread_id: id.clone(),
            text: format!("{rest} after"),
        },
        HarnessEvent::PromptFinished {
            thread_id: id,
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let events = s.service.on_harness_readable(&mut s.log).broadcasts;
    for event in &events {
        assert_private(&event.message);
    }
    for kind in ["thought", "text", "act-output"] {
        assert!(
            events
                .iter()
                .any(|b| b.message["event"] == kind && b.message.to_string().contains("[redacted]")),
            "{kind}"
        );
    }
    let resumed = s.resume();
    assert_private(&resumed);
    assert!(
        resumed["turns"][0]["answer"]
            .as_str()
            .unwrap()
            .contains("before [redacted] after")
    );
    s.check_storage();
}

#[test]
fn a_decline_or_a_timeout_ends_the_ask_without_a_file_or_another_prompt() {
    for end in ["decline", "timeout", "late", "disconnect", "end-turn", "stop"] {
        let mut s = Session::new("ask-first");
        if matches!(end, "timeout" | "late") {
            s.call["arguments"]["timeoutMs"] = json!(1);
        }
        let ask = s.ask();
        let later = json!({"op":"answer-secret","thread":s.thread,"request":ask["request"],"values":{"secret":SAMPLE}});
        match end {
            "decline" => {
                let reply = s.answer(&ask, Value::Null, "declined");
                assert_eq!(reply["ok"], false);
                assert_eq!(
                    s.service
                        .handle_request(4, false, true, &s.call, &mut s.log)
                        .reply
                        .unwrap(),
                    reply
                );
            }
            "timeout" | "late" => {
                std::thread::sleep(Duration::from_millis(4));
                let (events, replies) = if end == "late" {
                    let response = s.service.handle_request(1, true, false, &later, &mut s.log);
                    (response.broadcasts, s.service.take_peer_replies())
                } else {
                    let effects = s.service.on_wake(&mut s.log);
                    (effects.broadcasts, effects.replies)
                };
                assert!(
                    events
                        .iter()
                        .any(|b| b.message["answer"] == "timed_out" && b.message.get("secret").is_none())
                );
                assert_eq!(replies[0].message["ok"], false);
            }
            "disconnect" => {
                s.service.on_peer_gone(2);
                s.service.on_wake(&mut s.log);
            }
            "end-turn" => s.finish(),
            _ => {
                s.send(json!({"op":"stop","thread":s.thread}));
            }
        }
        assert_eq!(s.send(later)["code"], "no-request", "{end}");
        assert!(!s.runtime.0.join("crowbar-lever/secrets").exists(), "{end}");
        assert_ne!(s.resume()["turns"][0]["requests"][0]["state"], "waiting", "{end}");
    }
}

#[test]
fn read_only_callers_cannot_ask_and_a_native_helper_is_attributed() {
    let mut s = Session::new("plan");
    let refused = s.service.handle_request(2, false, true, &s.call, &mut s.log);
    assert_eq!(refused.reply.unwrap()["ok"], false);
    assert!(refused.broadcasts.is_empty());
    let mut s = Session::new("ask-first");
    s.handle.register_subagent("helper", None);
    s.handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: s.thread.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        launch: None,
    });
    s.service.on_harness_readable(&mut s.log);
    s.call["meta_session"] = json!("helper");
    let ask = s.ask();
    assert!(ask["subagent"].is_string());
    let reply = s.answer(&ask, json!({"secret":SAMPLE}), "provided");
    assert_eq!(reply["ok"], true);
    s.call["meta_session"] = json!("main");
    assert_ne!(s.ask()["request"], ask["request"]);
}

#[test]
fn read_only_delegation_overrides_a_writable_harness_mode() {
    for access in ["files-only", "commands"] {
        let mut s = Session::new("full-access");
        let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
        db.execute(
            "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                       VALUES ('group','folder',?1,1,'check','identity',1)",
            [&s.thread],
        )
        .unwrap();
        db.execute("INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
                       VALUES('item','high',0,1,0,'group',0,'fake','example','/tmp','read-only',?2,'working',2,?1,1)",[&s.thread, access]).unwrap();
        let result = s.service.handle_request(2, false, true, &s.call, &mut s.log);
        assert!(result.broadcasts.is_empty());
        assert_eq!(result.reply.unwrap()["ok"], false);
    }
}

#[test]
fn a_fork_has_no_private_files_and_does_not_shorten_the_parents_lifetime() {
    let mut s = Session::new("ask-first");
    let path = s.supply();
    s.finish();
    let forked = s
        .service
        .handle_request(
            4,
            true,
            false,
            &json!({"op":"fork-thread","thread":s.thread,"key":"fork"}),
            &mut s.log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut s.service, &mut s.log, 4));
    let fork = forked["thread"].as_str().unwrap();
    assert_ne!(fork, s.thread);
    let child = s.send(json!({"op":"resume","thread":fork}));
    assert_private(&child);
    assert!(!child.to_string().contains(path.to_str().unwrap()));
    assert!(!s.runtime.0.join("crowbar-lever/secrets").join(fork).exists());
    assert!(path.exists());
    s.send(json!({"op":"stop","thread":fork}));
    assert!(path.exists());
    let reader = File::open(&path).unwrap();
    s.send(json!({"op":"stop","thread":s.thread}));
    assert_erased(&path, reader);
}

#[test]
fn a_model_change_during_output_retires_files_and_keeps_redacting_the_turn() {
    let mut s = Session::new("ask-first");
    let path = s.supply();
    let reader = File::open(&path).unwrap();
    s.handle.push_events([
        HarnessEvent::ModelSet {
            thread_id: s.thread.clone(),
            turn: None,
            model: "example/second".into(),
            catalog: None,
        },
        HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: SAMPLE.into(),
        },
    ]);
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    assert_erased(&path, reader);
    s.finish();
    assert_eq!(s.resume()["turns"][0]["answer"], "[redacted]ok-1");
    s.check_storage();
}

#[test]
fn changing_model_and_deleting_the_thread_retire_its_files() {
    for action in ["model", "delete"] {
        let mut s = Session::new("ask-first");
        let path = s.supply();
        let reader = File::open(&path).unwrap();
        s.finish();
        if action == "model" {
            s.handle.push_event(HarnessEvent::ModelSet {
                thread_id: s.thread.clone(),
                turn: None,
                model: "example/second".into(),
                catalog: None,
            });
        } else {
            let request = json!({"op":"delete","thread":s.thread});
            let out = s.service.handle_request(4, true, false, &request, &mut s.log);
            assert!(out.reply.is_none(), "{:?}", out.reply);
            s.handle.push_event(HarnessEvent::SessionDeleted {
                thread_id: s.thread.clone(),
                result: Ok(()),
            });
        }
        s.service.on_harness_readable(&mut s.log);
        assert_erased(&path, reader);
    }
}

#[test]
fn archiving_a_working_turn_erases_its_files_and_discards_the_pending_prefix() {
    let mut s = Session::new("ask-first");
    s.call["arguments"]["fields"] = json!([
        {"name":"short","label":"First"},
        {"name":"long","label":"Second"}
    ]);
    let request = s.ask();
    let reply = s.answer(
        &request,
        json!({"short": SAMPLE, "long": format!("{SAMPLE}-extra")}),
        "provided",
    );
    let paths: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    let short = Path::new(paths["files"]["short"].as_str().unwrap());
    let reader = File::open(short).unwrap();
    s.handle.push_event(HarnessEvent::TextChunk {
        thread_id: s.thread.clone(),
        text: format!("Checking {SAMPLE} and {SAMPLE}"),
    });
    for event in s.service.on_harness_readable(&mut s.log).broadcasts {
        assert_private(&event.message);
    }
    let published = "Checking [redacted] and ";
    assert_eq!(s.resume()["turns"][0]["answer"], published);
    let archived = s
        .service
        .handle_request(1, true, false, &json!({"op":"archive","thread":s.thread}), &mut s.log);
    assert_eq!(archived.reply.unwrap()["reply"], "archived");
    assert_erased(short, reader);
    assert!(!Path::new(paths["files"]["long"].as_str().unwrap()).exists());
    for event in archived.broadcasts {
        assert_private(&event.message);
    }
    s.send(json!({"op":"archive","thread":s.thread,"archived":false}));
    assert_eq!(s.resume()["turns"][0]["answer"], published);
    s.check_storage();
}

#[test]
fn stopping_archiving_and_clean_shutdown_zero_the_unlinked_file_even_for_open_readers() {
    for action in ["stop", "stop-all", "archive", "shutdown"] {
        let mut s = Session::new("ask-first");
        let path = s.supply();
        let reader = File::open(&path).unwrap();
        if action == "shutdown" {
            s.service.shutdown(&mut s.log).unwrap();
        } else {
            if action == "archive" {
                s.finish();
                assert!(path.exists());
            }
            let reply = s.send(json!({"op":action,"thread":s.thread}));
            assert_ne!(reply["reply"], "error", "{action} {reply}");
        }
        assert_erased(&path, reader);
    }
}

#[test]
fn a_video_whose_escaped_address_holds_a_private_answer_is_not_kept() {
    let mut s = Session::new("ask-first");
    s.supply();
    s.service
        .set_viewer_for_test(s.dir.0.join("no-viewer"), Duration::from_secs(1));
    let escaped: String = SAMPLE.bytes().map(|byte| format!("%{byte:02X}")).collect();
    s.handle.push_event(HarnessEvent::TextChunk {
        thread_id: s.thread.clone(),
        text: format!(
            "![One](file:///films/{escaped}.mp4)\n\n![Two](file:///{escaped}/two.mp4)\n\n![Three](three.mp4)\n\n"
        ),
    });
    s.finish();
    let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
    let names: String = db
        .query_row("SELECT group_concat(name) FROM videos", [], |row| row.get(0))
        .unwrap();
    assert_eq!(names, "three.mp4");
    s.check_storage();
}

#[test]
fn a_private_answer_is_known_until_the_videos_of_a_stopped_turn_were_looked_at() {
    for all in [false, true] {
        let mut s = Session::new("ask-first");
        s.supply();
        s.service
            .set_viewer_for_test(s.dir.0.join("no-viewer"), Duration::from_secs(1));
        let films = s.dir.0.join("films");
        fs::create_dir(&films).unwrap();
        let real = films.join(format!("{SAMPLE}.mp4"));
        fs::write(&real, "film").unwrap();
        std::os::unix::fs::symlink(&real, s.dir.0.join("public.mp4")).unwrap();
        fs::write(s.dir.0.join("plain.mp4"), "film").unwrap();
        let escaped: String = SAMPLE.bytes().map(|byte| format!("%{byte:02X}")).collect();
        let stop = if all {
            json!({"op":"stop-all"})
        } else {
            json!({"op":"stop","thread":s.thread})
        };
        s.send(stop);
        s.handle.push_event(HarnessEvent::TextChunk {
            thread_id: s.thread.clone(),
            text: format!("![One](file:///films/{escaped}.mp4)\n\n![Two](public.mp4)\n\n![Three](plain.mp4)"),
        });
        s.handle.push_event(HarnessEvent::PromptFinished {
            thread_id: s.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Stopped,
        });
        s.service.on_harness_readable(&mut s.log);
        let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
        let found = |name: &str| -> bool {
            db.query_row("SELECT identity IS NOT NULL FROM videos WHERE name=?1", [name], |row| {
                row.get(0)
            })
            .unwrap()
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !found("plain.mp4") {
            assert!(std::time::Instant::now() < deadline, "the files were never looked for");
            s.service.on_wake(&mut s.log);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!found("public.mp4"));
        let rows: i64 = db
            .query_row("SELECT count(*) FROM videos", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2, "all: {all}");
        s.check_storage();
    }
}

#[test]
fn a_video_whose_real_path_holds_a_private_answer_is_kept_by_the_path_the_reply_gave() {
    let mut s = Session::new("ask-first");
    s.supply();
    s.service
        .set_viewer_for_test(s.dir.0.join("no-viewer"), Duration::from_secs(1));
    let folder = s.dir.0.join("films");
    fs::create_dir(&folder).unwrap();
    for (link, real) in [("public.mp4", SAMPLE), ("later.mp4", "plain")] {
        let real = folder.join(format!("{real}.mp4"));
        fs::write(&real, "film").unwrap();
        std::os::unix::fs::symlink(&real, s.dir.0.join(link)).unwrap();
    }
    s.handle.push_event(HarnessEvent::TextChunk {
        thread_id: s.thread.clone(),
        text: "![Public](public.mp4)\n\n![Later](later.mp4)\n\n".into(),
    });
    s.finish();
    let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
    let kept = |name: &str| -> (String, bool) {
        db.query_row(
            "SELECT path, identity IS NOT NULL FROM videos WHERE name=?1",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !kept("later.mp4").1 {
        assert!(std::time::Instant::now() < deadline, "the files were never looked for");
        s.service.on_wake(&mut s.log);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(kept("later.mp4").0.ends_with("films/plain.mp4"));
    let public = s.dir.0.join("public.mp4").display().to_string();
    assert_eq!(kept("public.mp4"), (public, false));
    s.check_storage();
}

#[test]
fn an_embedded_picture_cannot_keep_a_private_answer_in_an_escaped_or_real_path() {
    let mut s = Session::new("ask-first");
    s.supply();
    let folder = s.dir.0.join("charts");
    fs::create_dir(&folder).unwrap();
    let file = folder.join(format!("{SAMPLE}.png"));
    let image = image::RgbImage::from_pixel(32, 32, image::Rgb([8u8, 4, 2]));
    image.save(&file).unwrap();
    std::os::unix::fs::symlink(file, s.dir.0.join("alias.png")).unwrap();
    image.save(s.dir.0.join("allowed.png")).unwrap();
    let escaped: String = SAMPLE.bytes().map(|byte| format!("%{byte:02X}")).collect();
    s.handle.push_event(HarnessEvent::TextChunk {
        thread_id: s.thread.clone(),
        text: format!("![One](file:///charts/{escaped}.png)\n![Two](alias.png)\n![Three](allowed.png)\n\n"),
    });
    s.finish();
    let db = rusqlite::Connection::open(s.dir.0.join("lever.db")).unwrap();
    let kept = || {
        db.query_row(
            "SELECT count(*) FROM videos WHERE image_id IS NOT NULL AND name='allowed.png'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while kept() == 0 {
        assert!(std::time::Instant::now() < deadline);
        s.service.on_wake(&mut s.log);
        std::thread::sleep(Duration::from_millis(2));
    }
    let counts = db
        .query_row("SELECT count(*), count(image_id) FROM videos", [], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap();
    assert_eq!(counts, (2, 1));
    s.check_storage();
}
