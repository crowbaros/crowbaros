use super::*;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Instant;

struct Machine {
    service: Service,
    log: Log,
    replies: HashMap<u64, Value>,
}

impl Machine {
    fn start(dir: &TempDir) -> Self {
        let (service, _, log, _) = build_service(dir, full_capabilities(), None);
        Self {
            service,
            log,
            replies: HashMap::new(),
        }
    }

    fn send(&mut self, peer: u64, message: Value) {
        let result = self.service.handle_request(peer, true, false, &message, &mut self.log);
        if let Some(reply) = result.reply {
            self.replies.insert(peer, reply);
        }
    }

    fn wake(&mut self) {
        let replies = self.service.on_wake(&mut self.log).replies;
        for reply in replies.into_iter().chain(self.service.take_peer_replies()) {
            self.replies.insert(reply.peer_id, reply.message);
        }
    }
}

struct Pair([Machine; 2]);

impl Pair {
    fn answer(&mut self, side: usize, peer: u64) -> Value {
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(answer) = self.0[side].replies.remove(&peer) {
                assert_ne!(
                    answer["reply"], "error",
                    "peer {peer} on side {side}: {}",
                    answer["message"]
                );
                return answer;
            }
            for machine in &mut self.0 {
                machine.wake();
            }
            assert!(Instant::now() < deadline, "peer {peer} on side {side}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn ask(&mut self, side: usize, peer: u64, message: Value) -> Value {
        self.0[side].send(peer, message);
        self.answer(side, peer)
    }

    fn share(&mut self) -> (Value, Value) {
        let offer = self.ask(
            0,
            11,
            json!({"op":"fleet","action":"offer","name":"Writer","listen":"127.0.0.1:0"}),
        );
        self.0[0].send(11, json!({"op":"fleet","action":"wait"}));
        self.0[1].send(
            11,
            json!({"op":"fleet","action":"join","name":"Reader","address":offer["address"],"code":offer["code"]}),
        );
        let left = self.answer(0, 11);
        let right = self.answer(1, 11);
        let sides = [left["pair"].clone(), right["pair"].clone()];
        for (side, pair) in sides.iter().enumerate() {
            self.0[side].send(11, json!({"op":"fleet","action":"confirm","pair":pair}));
        }
        for side in 0..2 {
            assert_eq!(self.answer(side, 11)["result"], "paired");
        }
        let mut route = |side: usize| {
            let opened = self.ask(
                side,
                12,
                json!({"op":"fleet","action":"share-threads",
                "pair":sides[side],"listen":"127.0.0.1:0","accept_moves":true}),
            );
            self.0[side].send(12, json!({"op":"fleet","action":"wait"}));
            json!({"pair":sides[1-side],"address":opened["address"]})
        };
        (route(0), route(1))
    }
}

pub(crate) fn check_after_restart(dir: &TempDir, thread: &str) {
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute("UPDATE threads SET title='Private heading' WHERE id=?1", [thread])
        .unwrap();
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person)
                VALUES(?1,2,'Ordinary text','Public reply','done',2,1)",
        [thread],
    )
    .unwrap();
    drop(db);
    check_visible_history(dir, thread, "", "Ordinary text", "Public reply");
}

pub(crate) fn check_visible_history(dir: &TempDir, thread: &str, title: &str, message: &str, answer: &str) {
    let target = TempDir::new();
    let mut machines = Pair([Machine::start(dir), Machine::start(&target)]);
    let (owner, receiver) = machines.share();
    let list = machines.ask(
        1,
        13,
        json!({"op":"paired-threads","action":"refresh","destination":owner}),
    );
    let opened = machines.ask(
        1,
        14,
        json!({"op":"paired-threads","action":"open","destination":owner,"thread":thread}),
    );
    let cached = machines.ask(
        1,
        15,
        json!({"op":"paired-threads","action":"list","owner":owner["pair"]}),
    );
    let row = &list["page"]["threads"][0];
    let saved = &cached["page"]["threads"][0];
    assert_eq!(row["thread"], thread);
    assert_eq!(saved["thread"], thread);
    assert_eq!(
        [&row["title"], &opened["record"]["row"]["title"], &saved["title"]],
        [&json!(title); 3]
    );
    let review = machines.ask(
        0,
        15,
        json!({"op":"paired-threads","action":"review","destination":receiver,"thread":thread}),
    );
    let moved = machines.ask(
        0,
        16,
        json!({"op":"paired-threads","action":"move","review":review["review"]}),
    );
    assert_eq!(moved["result"], "moved");
    let resumed = machines.ask(1, 17, json!({"op":"resume","thread":moved["thread"]}));
    let received = machines.ask(1, 18, json!({"op":"paired-threads","action":"list"}));
    let record = &opened["record"];
    let review = &review["review"];
    assert_eq!(
        (
            record["withheld"] == true,
            record["turns"].as_array().unwrap().len(),
            review["withheld"] == 1,
            review["turns"] == 1,
            resumed["turns"].as_array().unwrap().len()
        ),
        (true, 1, true, true, 1)
    );
    assert_eq!(
        [&review["title"], &received["page"]["threads"][0]["title"]],
        [&json!(title); 2]
    );
    assert_eq!(record["turns"][0]["message"], message);
    assert_eq!(record["turns"][0]["answer"], answer);
    assert_eq!(resumed["turns"][0]["message"], message);
    assert!(resumed["turns"][0]["acts"].as_array().is_none_or(Vec::is_empty));
    assert_eq!(resumed["turns"][0]["answer"], answer);
    for mut machine in machines.0 {
        machine.service.shutdown(&mut machine.log).unwrap();
    }
}

#[test]
fn paired_privacy_survives_an_answered_inline_share() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({"op":"send","text":"Inspect a terminal"}),
        &mut log,
    );
    let thread = send.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "ses-term", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &thread);
    let asking = svc.handle_request(
        81,
        false,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session,
       "tool":"read_terminal","arguments":{"id":"0x1","scope":"visible"}}),
        &mut log,
    );
    assert!(asking.reply.is_none(), "{:?}", asking.reply);
    let card = asking
        .broadcasts
        .into_iter()
        .find(|b| b.message["event"] == "share-request")
        .unwrap();
    fulcrum.grant_use(&thread, "0x1", "allowance");
    let answered = svc.handle_request(
        1,
        false,
        false,
        &json!({"op":"answer-share","thread":thread,
       "request":card.message["request"],"answer":"allowance"}),
        &mut log,
    );
    assert_eq!(answered.reply.unwrap()["reply"], "ok");
    let push = svc.handle_request(
        210,
        true,
        false,
        &json!({"op":"terminal-text","scope":"visible","text":"Example output"}),
        &mut log,
    );
    assert_eq!(push.reply.unwrap()["accepted"], true);
    assert_eq!(svc.take_peer_replies()[0].peer_id, 81);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    svc.shutdown(&mut log).unwrap();
    check_after_restart(&dir, &thread);
}

#[test]
fn local_and_remote_lists_follow_the_same_live_desktop_question() {
    let dir = TempDir::new();
    let target = TempDir::new();
    let fulcrum = FakeShareFulcrum::with_manager(&dir.0, 2);
    let (mut service, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let sent = service.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","text":"Check the window"}),
        &mut log,
    );
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut service, &handle, &mut log, &thread, "ses-desktop", "ask-first");
    let mut machines = Pair([
        Machine {
            service,
            log,
            replies: HashMap::new(),
        },
        Machine::start(&target),
    ]);
    let (owner, _) = machines.share();
    for waiting in [true, false] {
        fulcrum.state.lock().unwrap().thread_asks = Some(if waiting { thread.clone() } else { String::new() });
        let deadline = Instant::now() + LIMIT;
        loop {
            let remote = machines.ask(
                1,
                13,
                json!({"op":"paired-threads","action":"refresh","destination":owner}),
            );
            let row = &remote["page"]["threads"][0];
            assert_eq!(row["thread"], thread);
            if row["waiting"] == waiting {
                break;
            }
            assert!(Instant::now() < deadline, "desktop prompt did not reach the visitor");
        }
        let local = machines.ask(0, 14, json!({"op":"paired-threads","action":"list"}));
        let row = &local["page"]["threads"][0];
        assert_eq!(row["thread"], thread);
        assert_eq!(row["waiting"], waiting);
    }
    for mut machine in machines.0 {
        machine.service.shutdown(&mut machine.log).unwrap();
    }
}

#[test]
fn a_desktop_share_never_starts_if_its_privacy_marker_cannot_be_saved() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let sent = svc.handle_request(1, false, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "ses-term", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &thread);
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_mark BEFORE UPDATE OF private_activity ON turns
        BEGIN SELECT RAISE(ABORT,'unavailable'); END;",
    )
    .unwrap();
    let refused = svc.handle_request(
        81,
        false,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session,
        "tool":"read_terminal","arguments":{"id":"0x1","scope":"visible"}}),
        &mut log,
    );
    assert!(refused.broadcasts.is_empty());
    let reply = refused.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("keep this turn private"));
    db.execute_batch("DROP TRIGGER reject_mark").unwrap();
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_different_local_harness_cannot_supply_access_for_an_arriving_thread() {
    let source = TempDir::new();
    let target = TempDir::new();
    let (mut service, handle, mut log, _) = build_service(&source, full_capabilities(), None);
    let sent = service.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","text":"Read the heading"}),
        &mut log,
    );
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut service, &handle, &mut log, &thread, "ses-book", "ask-first");
    finish_turn(&mut service, &handle, &mut log, &thread, 1);
    let mut machines = Pair([
        Machine {
            service,
            log,
            replies: HashMap::new(),
        },
        Machine::start(&target),
    ]);
    let (_, destination) = machines.share();
    let review = machines.ask(
        0,
        15,
        json!({"op":"paired-threads","action":"review","destination":destination,"thread":thread}),
    );
    let moved = machines.ask(
        0,
        16,
        json!({"op":"paired-threads","action":"move","review":review["review"]}),
    );
    assert_eq!(moved["result"], "moved");
    let id = &moved["thread"];
    let added = machines.ask(
        1,
        17,
        json!({"op":"add-instance","instance":{"id":"other","name":"Other","kind":"acp","program":"example"}}),
    );
    assert_eq!(added["reply"], "instance");
    let receiver = &mut machines.0[1];
    catalog::settle_instances(&mut receiver.service, &mut receiver.log);
    for instance in ["fake", "other"] {
        let send = json!({"op":"send","thread":id,"text":"Continue here","instance":instance});
        let refused = receiver
            .service
            .handle_request(18, true, false, &send, &mut receiver.log);
        let reply = refused
            .reply
            .unwrap_or_else(|| project_reply(&mut receiver.service, &mut receiver.log, 18));
        assert_eq!(reply["code"], "invalid-mode", "{reply}");
    }
    let resumed = machines.ask(1, 19, json!({"op":"resume","thread":id}));
    assert_eq!(resumed["mode"], crowbar_protocol::lever::CHOOSE_ACCESS);
    assert_eq!(resumed["instance"], "fake");
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 1);
    for mut machine in machines.0 {
        machine.service.shutdown(&mut machine.log).unwrap();
    }
}

#[test]
fn a_working_turn_that_later_requests_a_share_never_reaches_the_reader_or_its_cache() {
    let dir = TempDir::new();
    let visitor = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut service, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let sent = service.handle_request(
        1,
        false,
        false,
        &json!({"op":"send","text":"Inspect a terminal"}),
        &mut log,
    );
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut service, &handle, &mut log, &thread, "ses-term", "ask-first");
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "A partial answer".into(),
    });
    service.on_harness_readable(&mut log);
    let mut machines = Pair([
        Machine {
            service,
            log,
            replies: HashMap::new(),
        },
        Machine::start(&visitor),
    ]);
    let (owner, _) = machines.share();
    let local = machines.ask(0, 13, json!({"op":"paired-threads","action":"list"}));
    assert_eq!(local["page"]["threads"][0]["title"], "Inspect a terminal");
    let live = machines.ask(
        1,
        14,
        json!({"op":"paired-threads","action":"refresh","destination":owner}),
    );
    let opened = machines.ask(
        1,
        15,
        json!({"op":"paired-threads","action":"open","destination":owner,"thread":thread}),
    );
    let (auth, session) = mcp_credentials(&handle, &thread);
    let writer = &mut machines.0[0];
    let asking = writer.service.handle_request(
        81,
        false,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session,
        "tool":"read_terminal","arguments":{"id":"0x1","scope":"visible"}}),
        &mut writer.log,
    );
    assert!(asking.broadcasts.iter().any(|b| b.message["event"] == "share-request"));
    writer.service.on_peer_gone(12);
    let cached = machines.ask(
        1,
        16,
        json!({"op":"paired-threads","action":"list","owner":owner["pair"]}),
    );
    let row = &live["page"]["threads"][0];
    let record = &opened["record"];
    assert_eq!(row["thread"], thread);
    assert_eq!(row["state"], "working");
    assert_eq!(record["row"]["state"], "working");
    assert_eq!(cached["page"]["threads"][0]["thread"], thread);
    assert_eq!(
        (
            &row["title"],
            &record["row"]["title"],
            &record["turns"],
            &record["withheld"],
            &cached["page"]["threads"][0]["title"]
        ),
        (&json!(""), &json!(""), &json!([]), &json!(true), &json!(""))
    );
    for mut machine in machines.0 {
        machine.service.shutdown(&mut machine.log).unwrap();
    }
}

#[test]
fn paired_privacy_survives_a_windows_action() {
    desktop_action("windows", "list", false);
}

#[test]
fn paired_privacy_survives_a_workspace_action() {
    desktop_action("workspaces", "show", true);
}

fn desktop_action(thing: &str, act: &str, mutates: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let bin = dir.0.join("crowbar");
    let description = json!({"schema_version":1, "actions":[{
        "thing":thing,"act":act,"summary":"Desktop","description":"Desktop",
        "mutates":mutates,"needs_root":false,"input_schema":{"type":"object","properties":{}}
    }]});
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = describe ]; then\n  echo '{description}'\nelse\n  cat >/dev/null\n  echo 'Draft window'\nfi\n"
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    svc.set_crowbar_bin_for_test(bin);
    let sent = svc.handle_request(
        1,
        false,
        false,
        &json!({"op":"send","text":"Inspect the desktop"}),
        &mut log,
    );
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "ses-desktop", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &thread);
    let called = svc.handle_request(
        81,
        false,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session,"tool":format!("{thing}_{act}"),"arguments":{}}),
        &mut log,
    );
    assert!(called.reply.is_none(), "{:?}", called.reply);
    let answer = project_reply(&mut svc, &mut log, 81);
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(answer["text"].as_str().unwrap().contains("Draft window"));
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Draft window".into(),
    });
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    svc.shutdown(&mut log).unwrap();
    check_after_restart(&dir, &thread);
}

#[test]
fn paired_privacy_shares_answer_text_but_never_command_details_from_a_harness_shell() {
    let dir = TempDir::new();
    let (mut service, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = service.handle_request(
        1,
        false,
        false,
        &json!({"op":"send","text":"Check the desktop"}),
        &mut log,
    );
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut service, &handle, &mut log, &thread, "ses-shell", "ask-first");
    handle.push_events([
        HarnessEvent::Act {
            thread_id: thread.clone(),
            harness_call_id: "command-1".into(),
            is_new: true,
            kind: Some("command".into()),
            title: Some("crowbar windows list".into()),
            state: Some("done".into()),
            detail: Some("Draft window, Notes window".into()),
        },
        HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Draft window".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    service.on_harness_readable(&mut log);
    let local = service
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert!(local.to_string().contains("Notes window"), "{local}");
    service.shutdown(&mut log).unwrap();
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person,private_activity)
         VALUES(?1,2,'Private follow-up','Other window','done',2,1,1)",
        [&thread],
    )
    .unwrap();
    drop(db);
    check_visible_history(&dir, &thread, "Check the desktop", "Check the desktop", "Draft window");
}
