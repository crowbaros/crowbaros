use super::*;

const ROOT: &str = "11111111-1111-4111-8111-111111111111";
const OAK: &str = "22222222-2222-4222-8222-222222222222";
const PINE: &str = "33333333-3333-4333-8333-333333333333";
const MESSAGE: &str = "44444444-4444-4444-8444-444444444444";
const CALL: &str = "call_12345";

fn generated(dir: &TempDir, session: &str) -> std::path::PathBuf {
    dir.0
        .join("work profile/antigravity-cli/brain")
        .join(session)
        .join(".system_generated")
}

fn record(dir: &TempDir, session: &str, path: &str, data: &Value) {
    write_atomic(&generated(dir, session).join(path), &serde_json::to_vec(data).unwrap());
}

fn message(from: &str, to: &str, call: &str, name: &str, args: &Value) -> Value {
    json!({
        "id":MESSAGE,"sender":from,"recipient":to,"content":"internal text",
        "timestamp":"2026-01-02T04:05:06.000011Z","sourceMetadata":{"rootConversationId":ROOT,"conversationId":from,"tool":{"conversationId":from,"toolCall":{
            "id":call,"name":name,"argumentsJson":args.to_string(),"thinkingSignature":"internal signature"
        }}}
    })
}

fn worker(dir: &TempDir, id: &str, role: &str, name: &str, args: &Value) {
    record(
        dir,
        ROOT,
        &format!("subagents/{id}.json"),
        &json!({
            "conversationId":id,"state":"SUBAGENT_STATE_ALIVE",
            "subagentDescriptor":{"role":role,"typeName":if name=="swarm" {"worker"} else {"self"}}
        }),
    );
    record(
        dir,
        id,
        &format!("messages/{MESSAGE}.json"),
        &message(ROOT, id, CALL, name, args),
    );
}

fn launch(name: &str, args: &Value) -> Vec<Value> {
    let mut steps = vec![json!({"kind":"title","title":"Check the index"})];
    for (update, status) in [("tool_call", "in_progress"), ("tool_call_update", "completed")] {
        steps.push(json!({"kind":"unknown","update":{
            "sessionUpdate":update,"name":name,"kind":"other","toolCallId":CALL,"status":status,
            "title":format!("Run {name}"),"rawInput":args
        }}));
    }
    steps
}

fn start(dir: &TempDir, script: &Value) -> (RunningLever, std::os::unix::net::UnixStream, String) {
    let path = write_script(&dir.0, script);
    let lever = start_antigravity_stub(dir, &path);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(&mut peer, json!({"op":"send","instance":"work","text":"check"}));
    (lever, peer, sent["thread"].as_str().unwrap().to_owned())
}

fn script(steps: Vec<Value>) -> Value {
    json!({
        "agent_info":{"name":"Antigravity ACP Server","version":"1.5.29"},
        "session_id":ROOT,"modes":true,"mode_values":["default"],"load_session":true,
        "turns":[{"match":"check","steps":steps},{"match":"again","steps":[{"kind":"text","text":"Ready."}]}]
    })
}

fn ask_worker() -> Value {
    json!({"kind":"ask","id":format!("{OAK}:call_456"),"title":"Print a word",
        "options":[{"kind":"allow_once","optionId":"once","name":"Allow once"},{"kind":"reject_once","optionId":"reject","name":"Deny"}],
        "raw_input":{"CommandLine":"printf oak"},"output":"oak"})
}

fn assert_coordinator_cancelled(dir: &TempDir) {
    let cancels: Vec<_> = live_log_entries(&dir.0.join("stub.log"))
        .into_iter()
        .filter(|rpc| rpc["method"] == "session/cancel")
        .map(|rpc| rpc["params"]["sessionId"].clone())
        .collect();
    assert_eq!(cancels, [ROOT]);
}

#[test]
fn antigravity_links_a_workers_command_and_request_only_to_its_own_row() {
    for stop in [false, true] {
        let dir = TempDir::new();
        let args = json!({"Role":"checker","TypeName":"self","Prompt":"Check the index.\n<shared-selection>internal share</shared-selection>"});
        worker(&dir, OAK, "checker", "invoke_subagent", &args);
        let stale = "55555555-5555-4555-8555-555555555555";
        let mut old = message(
            OAK,
            ROOT,
            "call_12",
            "send_message",
            &json!({"Recipient":ROOT,"Message":"stale"}),
        );
        old["id"] = json!(stale);
        old["content"] = json!("stale");
        old["timestamp"] = json!("2026-01-02T04:05:05.000000Z");
        record(&dir, ROOT, &format!("messages/{stale}.json"), &old);
        let mut steps = launch("invoke_subagent", &args);
        steps.push(ask_worker());
        steps.push(json!({"kind":"text","text":"Finished."}));
        let script = script(steps);
        let (mut lever, mut peer, thread) = start(&dir, &script);
        let req = read_until(&mut peer, |f| f["event"] == "request");
        assert_eq!(req["detail"], "printf oak");
        let sub = req["subagent"].as_str().expect("the worker asked");
        assert!(sub.starts_with("sub-"));
        let waiting = resume(&mut peer, &thread);
        let turn = &waiting["turns"][0];
        let row = &turn["subagents"][0];
        assert_eq!(row["subagent"], sub);
        assert_eq!(row["state"], "working");
        assert_eq!(row["title"], "checker");
        assert_eq!(
            row["messages"],
            json!([{"role":"prompt","text":"Check the index.","order":0}])
        );
        assert_eq!(row["acts"][0]["act"], req["act"]);
        assert_eq!(turn["requests"][0]["subagent"], sub);
        assert_eq!(turn["acts"].as_array().unwrap().len(), 1);
        let command = if stop {
            json!({"op":"stop","thread":thread})
        } else {
            let mut report = message(
                OAK,
                ROOT,
                "call_678",
                "send_message",
                &json!({"Recipient":ROOT,"Message":"Clear."}),
            );
            report["content"] = json!("Clear.");
            report["timestamp"] = json!("2026-01-02T04:05:08.000011Z");
            record(&dir, ROOT, &format!("messages/{MESSAGE}.json"), &report);
            json!({"op":"answer","thread":thread,"request":req["request"],"answer":"once"})
        };
        assert_eq!(ask_lever(&mut peer, command)["reply"], "ok");
        let events = turn_events(&mut peer, &thread, 1);
        let state = if stop { "stopped" } else { "done" };
        assert_eq!(events.last().unwrap()["event"], state);
        assert!(
            events
                .iter()
                .any(|e| e["event"] == "subagent" && e["subagent"] == sub && e["state"] == state)
        );
        let saved = resume(&mut peer, &thread);
        assert_eq!(saved["working"], false);
        let turn = &saved["turns"][0];
        assert_eq!(turn["subagents"][0]["state"], state);
        if stop {
            assert_eq!(turn["requests"][0]["state"], "withdrawn");
            assert_eq!(turn["subagents"][0]["acts"][0]["state"], "failed");
            assert_eq!(
                turn["subagents"][0]["acts"][0]["detail"],
                "The user declined this tool call"
            );
        } else {
            assert_eq!(
                turn["subagents"][0]["messages"][1],
                json!({"role":"answer","text":"Clear.","order":2})
            );
            assert_eq!(turn["subagents"][0]["acts"][0]["state"], "done");
            assert_eq!(turn["requests"][0]["answer"], "once");
        }
        for hidden in [ROOT, OAK, CALL, "internal", "stale"] {
            assert!(!json!([req, waiting, events, saved]).to_string().contains(hidden));
        }
        let (_, turn) = send(&mut peer, Some(&thread), "again");
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Ready.");
        if stop {
            assert_coordinator_cancelled(&dir);
        }
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_stop_rejects_late_swarm_requests_and_keeps_the_worker_stopped() {
    let dir = TempDir::new();
    let args = json!({"action":"add","name":"oak","tasks":["Check."]});
    worker(&dir, OAK, "Swarm Worker (oak)", "swarm", &args);
    record(
        &dir,
        ROOT,
        "swarm/members.json",
        &json!({"members":{
            "coordinator":{"conversation_id":ROOT},"oak":{"conversation_id":OAK}
        }}),
    );
    write_atomic(&generated(&dir, ROOT).join("swarm/board.jsonl"), b"");
    let mut steps = launch("swarm", &args);
    steps.push(json!({"kind":"unknown","update":{
        "sessionUpdate":"tool_call","kind":"read","toolCallId":format!("{OAK}:call_788"),
        "title":"Read fixture","status":"completed"
    }}));
    let call = format!("{OAK}:call_789");
    steps.push(json!({"kind":"unknown","update":{
        "sessionUpdate":"tool_call","kind":"execute","toolCallId":call,"title":"Run command","status":"in_progress"
    }}));
    steps.push(json!({"kind":"text","text":"Running."}));
    let mut setup = script(steps);
    setup["turns"][0]["stall"] = json!(true);
    let mut during_stop = ask_worker();
    during_stop["id"] = json!(format!("{OAK}:call_790"));
    during_stop["request_without_call"] = json!(true);
    setup["turns"][0]["ask_on_cancel"] = during_stop;
    setup["turns"][0]["after"] = json!([
        {"kind":"unknown","update":{"sessionUpdate":"tool_call_update","toolCallId":call,"kind":"execute","status":"failed"}},
        {"kind":"unknown","update":{
            "sessionUpdate":"tool_call","toolCallId":format!("{OAK}:call_456"),
            "kind":"execute","title":"Print a word","status":"pending"
        }},
        ask_worker()
    ]);
    setup["turns"][1]["steps"] = json!([
        setup["turns"][0]["after"][0],
        {"kind":"unknown","update":{
            "sessionUpdate":"tool_call_update","toolCallId":format!("{OAK}:call_456"),
            "kind":"execute","status":"failed"
        }},
        {"kind":"text","text":"Ready."}
    ]);
    let (mut lever, mut peer, thread) = start(&dir, &setup);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Running.");
    let stop = ask_lever(&mut peer, json!({"op":"stop","thread":thread}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "stopped");
    let log = dir.0.join("stub.log");
    wait_until("worker requests cancelled during and after Stop", || {
        stub_heard(&log) == ["cancelled", "cancelled"]
    });
    assert_coordinator_cancelled(&dir);
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["working"], false, "{saved}");
    assert_eq!(saved["turns"].as_array().unwrap().len(), 1);
    let stopped = &saved["turns"][0];
    assert_eq!(stopped["acts"].as_array().unwrap().len(), 1, "{stopped}");
    assert_eq!(stopped["subagents"][0]["state"], "stopped", "{stopped}");
    let acts = stopped["subagents"][0]["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 2);
    assert_eq!(acts[0]["state"], "done");
    assert_eq!(acts[1]["state"], "failed");
    assert_eq!(stopped["requests"], json!([]));
    let (_, turn) = send(&mut peer, Some(&thread), "again");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Ready.");
    let resumed = resume(&mut peer, &thread);
    assert_eq!(resumed["turns"][0], *stopped);
    assert_eq!(resumed["turns"][1]["acts"], json!([]));
    assert!(resumed["turns"][1]["requests"].as_array().is_none_or(Vec::is_empty));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_matches_swarm_reports_to_the_worker_in_a_batch() {
    let dir = TempDir::new();
    let args = json!({"action":"add","name":"tree","brief":"Check.","tasks":["One.","Two."]});
    worker(&dir, PINE, "Swarm Worker (tree-2)", "swarm", &args);
    worker(&dir, OAK, "Swarm Worker (tree-1)", "swarm", &args);
    record(
        &dir,
        ROOT,
        "swarm/members.json",
        &json!({"members":{
            "coordinator":{"conversation_id":ROOT},"tree-1":{"conversation_id":OAK},"tree-2":{"conversation_id":PINE}
        }}),
    );
    let board = generated(&dir, ROOT).join("swarm/board.jsonl");
    let first = json!({"agent":"tree-1","seq":1,"text":"stale"});
    write_atomic(&board, format!("{first}\n").as_bytes());
    let mut steps = launch("swarm", &args);
    steps.push(steps[2].clone());
    steps.push(ask_worker());
    let (mut lever, mut peer, thread) = start(&dir, &script(steps));
    let req = read_until(&mut peer, |f| f["event"] == "request");
    let second = json!({"agent":"tree-2","seq":2,"text":"Pine.\n<shared-tree>internal share</shared-tree>"});
    let third = json!({"agent":"tree-1","seq":3,"text":"Oak."});
    write_atomic(&board, format!("{first}\n{second}\n{third}\n").as_bytes());
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"answer","thread":thread,"request":req["request"],"answer":"once"})
        )["reply"],
        "ok"
    );
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    let saved = resume(&mut peer, &thread);
    let rows = saved["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (index, (name, task, reply)) in [("tree-1", "One.", "Oak."), ("tree-2", "Two.", "Pine.")]
        .into_iter()
        .enumerate()
    {
        let row = &rows[index];
        assert_eq!(row["title"], name);
        assert_eq!(row["state"], "done");
        assert_eq!(
            row["messages"],
            json!([{"role":"prompt","text":format!("Check.\n\n{task}"),"order":0},{"role":"answer","text":reply,"order":2 - index}])
        );
        assert_eq!(row["subagent"] == req["subagent"], index == 0);
    }
    for token in ["stale", "internal", ROOT, OAK, PINE] {
        assert!(!json!([events, saved]).to_string().contains(token));
    }
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_keeps_unverified_commands_on_the_parent_and_still_asks() {
    for fault in [
        "old_version",
        "other_server",
        "wrong_root",
        "wrong_args",
        "wrong_id",
        "other_profile",
        "ambiguous",
        "link",
        "hard_link",
        "too_large",
        "failed",
        "reused",
        "other_kind",
        "mcp",
        "partial_conflict",
        "no_start",
        "bad_start",
        "bad_completion",
        "unrecognized_session",
    ] {
        let dir = TempDir::new();
        let args = json!({"Role":"checker","TypeName":"self","Prompt":"Check."});
        let name = "invoke_subagent";
        worker(&dir, OAK, "checker", name, &args);
        let mut steps = launch(name, &args);
        let file = generated(&dir, OAK).join(format!("messages/{MESSAGE}.json"));
        let other = dir.0.join("another-profile.json");
        let mut msg = message(ROOT, OAK, CALL, name, &args);
        match fault {
            "wrong_root" => msg["sourceMetadata"]["rootConversationId"] = json!(PINE),
            "wrong_args" => msg["sourceMetadata"]["tool"]["toolCall"]["argumentsJson"] = json!("{}"),
            "wrong_id" => msg["id"] = json!(PINE),
            "other_profile" => {
                std::fs::rename(generated(&dir, OAK), dir.0.join("different")).unwrap();
            }
            "ambiguous" => worker(&dir, PINE, "checker", name, &args),
            "link" => {
                std::fs::rename(&file, &other).unwrap();
                std::os::unix::fs::symlink(&other, &file).unwrap();
            }
            "hard_link" => std::fs::hard_link(&file, &other).unwrap(),
            "too_large" => msg["content"] = json!("x".repeat(140 * 1024)),
            "failed" | "reused" | "partial_conflict" => {
                let mut middle = steps[2].clone();
                match fault {
                    "failed" => middle["update"]["status"] = json!("failed"),
                    "reused" => middle = steps[1].clone(),
                    _ => {
                        middle["update"] = json!({"sessionUpdate":"tool_call_update","toolCallId":CALL,"name":"other"});
                    }
                }
                steps.insert(2, middle);
            }
            "bad_start" => steps[1]["update"]["_meta"] = json!("invalid"),
            "bad_completion" => steps[2]["update"]["_meta"] = json!("invalid"),
            "other_kind" => steps[1]["update"]["kind"] = json!("execute"),
            "mcp" => steps[2]["update"]["_meta"] = json!({"is_mcp_tool_call":true}),
            "no_start" => {
                steps.remove(1);
            }
            _ => {}
        }
        if matches!(fault, "wrong_root" | "wrong_args" | "wrong_id" | "too_large") {
            record(&dir, OAK, &format!("messages/{MESSAGE}.json"), &msg);
        }
        steps.push(ask_worker());
        let mut setup = script(steps);
        if fault == "unrecognized_session" {
            setup["session_id"] = json!("another-session");
        }
        if fault == "old_version" {
            setup["agent_info"]["version"] = json!("1.4.9");
        }
        if fault == "other_server" {
            setup["agent_info"]["name"] = json!("Example");
        }
        let (mut lever, mut peer, thread) = start(&dir, &setup);
        let req = read_until(&mut peer, |f| {
            matches!(f["event"].as_str(), Some("request" | "stopped" | "done" | "failed"))
        });
        assert_eq!(req["event"], "request", "{fault}");
        assert!(req["subagent"].is_null(), "{fault}");
        assert_eq!(req["detail"], "printf oak");
        assert_eq!(
            ask_lever(
                &mut peer,
                json!({"op":"answer","thread":thread,"request":req["request"],"answer":"no"})
            )["reply"],
            "ok"
        );
        let _ = turn_events(&mut peer, &thread, 1);
        let saved = resume(&mut peer, &thread);
        assert!(
            saved["turns"][0]["subagents"].as_array().is_none_or(Vec::is_empty),
            "{fault}"
        );
        assert_eq!(saved["turns"][0]["requests"][0]["answer"], "no");
        assert!(!saved.to_string().contains("internal"));
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_keeps_the_worker_through_steering_and_requires_a_new_report() {
    let dir = TempDir::new();
    let args = json!({"Role":"checker","TypeName":"self","Prompt":"Check again."});
    worker(&dir, OAK, "checker", "invoke_subagent", &args);
    let mut steps = launch("invoke_subagent", &args);
    steps.push(json!({"kind":"text","text":"Looking."}));
    let mut setup = script(steps);
    setup["turns"][0]["wait_for_prompt"] = json!(true);
    setup["turns"][1]["steps"] = json!([ask_worker()]);
    let (mut lever, mut peer, thread) = start(&dir, &setup);
    read_until(&mut peer, |f| f["text"] == "Looking.");
    let mut sender = handshake(&lever.person);
    assert_eq!(
        ask_lever(&mut sender, json!({"op":"send","thread":thread,"text":"again"}))["reply"],
        "steered"
    );
    let req = read_until(&mut peer, |f| f["event"] == "request");
    assert!(req["subagent"].is_string());
    let mut report = message(
        OAK,
        ROOT,
        "call_123",
        "send_message",
        &json!({"Recipient":ROOT,"Message":"hidden"}),
    );
    report["content"] = json!("hidden");
    report["timestamp"] = json!("2026-01-02T04:05:07Z");
    report["hideFromUser"] = json!(true);
    record(&dir, ROOT, &format!("messages/{MESSAGE}.json"), &report);
    assert_eq!(
        ask_lever(
            &mut sender,
            json!({"op":"answer","thread":thread,"request":req["request"],"answer":"once"})
        )["reply"],
        "ok"
    );
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["turns"].as_array().unwrap().len(), 1);
    let worker = &saved["turns"][0]["subagents"][0];
    assert_eq!(worker["subagent"], req["subagent"]);
    assert_eq!(worker["state"], "failed");
    assert_eq!(worker["messages"].as_array().unwrap().len(), 1);
    assert_eq!(worker["acts"][0]["state"], "done");
    assert!(!json!([events, saved]).to_string().contains("hidden"));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_requires_the_same_board_and_roster_to_show_a_worker_reply() {
    for fault in ["replaced", "sequence", "roster", "coordinator", "notice", "share"] {
        let dir = TempDir::new();
        let args = json!({"action":"add","name":"tree","brief":"Check."});
        worker(&dir, OAK, "Swarm Worker (tree)", "swarm", &args);
        let mut roster = json!({"members":{"coordinator":{"conversation_id":ROOT},"tree":{"conversation_id":OAK}}});
        record(&dir, ROOT, "swarm/members.json", &roster);
        let board = generated(&dir, ROOT).join("swarm/board.jsonl");
        let mut first = json!({"agent":"coordinator","kind":"brief","seq":1,"text":"Check."});
        write_atomic(&board, format!("{first}\n").as_bytes());
        let mut steps = launch("swarm", &args);
        steps.push(ask_worker());
        let (mut lever, mut peer, thread) = start(&dir, &script(steps));
        let req = read_until(&mut peer, |f| f["event"] == "request");
        assert!(req["subagent"].is_string(), "{fault}");
        let mut reply = json!({"agent":"tree","seq":2,"text":"internal"});
        match fault {
            "replaced" => first["text"] = json!("Other."),
            "sequence" => reply["seq"] = json!(1),
            "roster" => roster["members"]["tree"]["conversation_id"] = json!(PINE),
            "coordinator" => roster["members"]["coordinator"]["conversation_id"] = json!(PINE),
            "notice" => reply["kind"] = json!("brief"),
            "share" => reply["text"] = json!("<shared-tree>internal</shared-tree>"),
            _ => unreachable!(),
        }
        record(&dir, ROOT, "swarm/members.json", &roster);
        write_atomic(&board, format!("{first}\n{reply}\n").as_bytes());
        assert_eq!(
            ask_lever(
                &mut peer,
                json!({"op":"answer","thread":thread,"request":req["request"],"answer":"once"})
            )["reply"],
            "ok"
        );
        let events = turn_events(&mut peer, &thread, 1);
        assert_eq!(events.last().unwrap()["event"], "done");
        let saved = resume(&mut peer, &thread);
        let row = &saved["turns"][0]["subagents"][0];
        assert_eq!(row["state"], "failed", "{fault}");
        assert_eq!(row["messages"].as_array().unwrap().len(), 1);
        assert!(!json!([events, saved]).to_string().contains("internal"));
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_attaches_a_workers_question_to_the_worker() {
    for stop in [false, true] {
        let dir = TempDir::new();
        let args = json!({"Role":"checker","TypeName":"self","Prompt":"Check with the person."});
        worker(&dir, OAK, "checker", "invoke_subagent", &args);
        let mut steps = launch("invoke_subagent", &args);
        let mut call = question_call();
        let mut form = question_form();
        call["update"]["toolCallId"] = json!(format!("{OAK}:call_341"));
        form["params"]["toolCallId"] = call["update"]["toolCallId"].clone();
        steps.extend([call, form]);
        let mut setup = script(steps);
        setup["turns"][0]["stall"] = json!(stop);
        setup["turns"][0]["cancel_with_error"] = json!(stop);
        let (mut lever, mut peer, thread) = start(&dir, &setup);
        let req = read_until(&mut peer, |f| {
            matches!(f["event"].as_str(), Some("request" | "done" | "failed"))
        });
        assert_eq!(req["event"], "request");
        assert!(req["subagent"].is_string());
        assert_eq!(req["questions"][0]["prompt"], "Pick a fruit");
        let command = if stop {
            json!({"op":"stop","thread":thread})
        } else {
            json!({"op":"answer","thread":thread,"request":req["request"],"answer":"reply","responses":{"q1":"Pear","q2":"Green"}})
        };
        assert_eq!(ask_lever(&mut peer, command)["reply"], "ok");
        let events = turn_events(&mut peer, &thread, 1);
        assert_eq!(events.last().unwrap()["event"], if stop { "stopped" } else { "done" });
        let saved = resume(&mut peer, &thread);
        assert_eq!(saved["turns"][0]["subagents"][0]["subagent"], req["subagent"]);
        assert_eq!(
            saved["turns"][0]["requests"][0]["state"],
            if stop { "withdrawn" } else { "answered" }
        );
        let action = if stop {
            json!({"action":"cancel"})
        } else {
            json!({"action":"accept","content":{"q1":"2","q2":["2"]}})
        };
        assert_eq!(
            question_frames(&dir).iter().filter(|f| f["result"] == action).count(),
            1
        );
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_shows_an_earlier_workers_activity_on_the_live_parent_even_after_restart() {
    for restart in [false, true] {
        let dir = TempDir::new();
        let args = json!({"Role":"checker","TypeName":"self","Prompt":"Check."});
        worker(&dir, OAK, "checker", "invoke_subagent", &args);
        let launch = launch("invoke_subagent", &args);
        let mut setup = script(launch.clone());
        let act = json!({"kind":"unknown","update":{
            "sessionUpdate":"tool_call","kind":"execute","toolCallId":format!("{OAK}:call_125"),
            "title":"Read a word","status":"in_progress"
        }});
        let done = json!({"kind":"unknown","update":{
            "sessionUpdate":"tool_call_update","toolCallId":format!("{OAK}:call_125"),"status":"completed"
        }});
        setup["turns"][1]["steps"] = json!([launch[1], launch[2], act, done, ask_worker()]);
        let (mut lever, mut peer, thread) = start(&dir, &setup);
        assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "done");
        let first = resume(&mut peer, &thread)["turns"][0]["subagents"][0].clone();
        assert_eq!(first["state"], "failed");
        if restart {
            lever.signal(libc::SIGTERM);
            assert_eq!(lever.wait().code(), Some(0));
            lever = start_antigravity_stub(&dir, &write_script(&dir.0, &setup));
            peer = handshake(&lever.person);
        }
        let (_, turn) = send(&mut peer, Some(&thread), "again");
        let req = read_until(&mut peer, |f| {
            matches!(f["event"].as_str(), Some("request" | "done" | "failed" | "stopped"))
        });
        assert_eq!(req["event"], "request", "restart={restart}");
        assert_eq!(req["turn"], turn);
        assert!(req["subagent"].is_null());
        assert_eq!(req["title"], "Worker from an earlier turn · Print a word");
        assert_eq!(req["detail"], "printf oak");
        assert!(stub_heard(&dir.0.join("stub.log")).is_empty());
        assert_eq!(
            ask_lever(
                &mut peer,
                json!({"op":"answer","thread":thread,"request":req["request"],"answer":"no"})
            )["reply"],
            "ok"
        );
        let _ = turn_events(&mut peer, &thread, turn);
        let saved = resume(&mut peer, &thread);
        assert_eq!(saved["turns"][0]["subagents"][0], first);
        let second = &saved["turns"][1];
        assert!(second["subagents"].as_array().is_none_or(Vec::is_empty));
        assert!(
            second["acts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["title"] == "Read a word" && a["state"] == "done")
        );
        assert_eq!(second["requests"][0]["answer"], "no");
        assert!(!saved.to_string().contains(OAK));
        assert_eq!(stub_heard(&dir.0.join("stub.log")), ["reject"]);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_keeps_a_report_written_between_launch_and_lookup() {
    let dir = TempDir::new();
    let args = json!({"Role":"checker","TypeName":"self","Prompt":"Check."});
    worker(&dir, OAK, "checker", "invoke_subagent", &args);
    let mut report = message(
        OAK,
        ROOT,
        "call_234",
        "send_message",
        &json!({"Recipient":ROOT,"Message":"Clear."}),
    );
    report["timestamp"] = json!("2026-01-02T04:05:06.000012Z");
    report["content"] = json!("Clear.");
    record(&dir, ROOT, &format!("messages/{MESSAGE}.json"), &report);
    let (mut lever, mut peer, thread) = start(&dir, &script(launch("invoke_subagent", &args)));
    assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "done");
    let saved = resume(&mut peer, &thread);
    let row = &saved["turns"][0]["subagents"][0];
    assert_eq!(row["state"], "done");
    assert_eq!(row["messages"][1]["text"], "Clear.");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn check_swarm_bridge(dir: &TempDir, live: bool) {
    let frames = live_log_entries(&dir.0.join("stub.log"));
    let server = frames
        .iter()
        .filter_map(|f| f["params"]["mcpServers"].as_array())
        .flatten()
        .find(|server| server["name"].as_str().is_some_and(|name| name.starts_with("crowbar_")))
        .unwrap();
    let env = server["env"].as_array().unwrap();
    let field = |name: &str| {
        env.iter().find(|v| v["name"] == name).unwrap()["value"]
            .as_str()
            .unwrap()
    };
    let mut bridge = handshake(Path::new(field("CROWBAR_MCP_SOCKET")));
    let auth = field("CROWBAR_MCP_AUTH");
    let token = field("CROWBAR_MCP_SESSION");
    assert!(!token.is_empty());
    assert_eq!(
        field("CROWBAR_MCP_META_SESSION_KEY"),
        "conversation:antigravity.google/"
    );
    let list = ask_lever(&mut bridge, json!({"op":"mcp-list-tools","auth":auth}));
    let tools = list["tools"].as_array().unwrap();
    let waits = ask_lever(
        &mut bridge,
        json!({
            "op":"mcp-call", "auth":auth, "session":token, "tool":"list_waits", "arguments":{}
        }),
    );
    assert_eq!(waits["ok"], live);
    if live {
        assert_eq!(
            serde_json::from_str::<Value>(waits["text"].as_str().unwrap()).unwrap(),
            json!({"waits":[]})
        );
    }
    for (tool, args) in [
        ("review_targets", json!({})),
        (
            "delegate",
            json!({"key":"one","assignments":[{
                "instance":"work","model":"gemini-4-neon","effort":"high","brief":"Check the fixture"
            }]}),
        ),
        ("task_result", json!({"task":"one"})),
        ("cancel_task", json!({"task":"one"})),
    ] {
        assert!(tools.iter().any(|t| t["name"] == tool), "{tool}");
        for evidence in [Some(OAK), Some("other-agent"), Some("oak")] {
            let reply = ask_lever(
                &mut bridge,
                json!({
                    "op":"mcp-call", "auth":auth, "session":token, "meta_session":evidence, "tool":tool, "arguments":args
                }),
            );
            assert_eq!(reply["ok"], false, "{tool}");
            assert!(reply["text"].as_str().unwrap().contains("live main session"), "{tool}");
        }
    }
}

#[test]
fn antigravity_keeps_delegation_closed_for_new_and_returning_workers() {
    let dir = TempDir::new();
    let args = json!({"action":"add","name":"oak","tasks":["Check."]});
    worker(&dir, OAK, "Swarm Worker (oak)", "swarm", &args);
    record(
        &dir,
        ROOT,
        "swarm/members.json",
        &json!({"members":{
            "coordinator":{"conversation_id":ROOT},"oak":{"conversation_id":OAK}
        }}),
    );
    let board = generated(&dir, ROOT).join("swarm/board.jsonl");
    write_atomic(&board, b"");
    let mut steps = launch("swarm", &args);
    let mut call = question_call();
    let mut form = question_form();
    call["update"]["toolCallId"] = json!(format!("{OAK}:call_341"));
    form["params"]["toolCallId"] = call["update"]["toolCallId"].clone();
    steps.extend([call, form]);
    let mut setup = script(steps);
    setup["agent_info"]["version"] = json!("1.5.30");
    setup["turns"][1]["steps"] = json!([ask_worker()]);
    setup["turns"][1]["stall"] = json!(true);
    let (mut lever, mut peer, thread) = start(&dir, &setup);
    let question = read_until(&mut peer, |v| v["event"] == "request");
    assert!(question["subagent"].is_string());
    check_swarm_bridge(&dir, true);
    let report = json!({"agent":"oak","seq":1,"text":"Oak checked."});
    write_atomic(&board, format!("{report}\n").as_bytes());
    let answered = ask_lever(
        &mut peer,
        json!({
            "op":"answer","thread":thread,"request":question["request"],"answer":"reply","responses":{"q1":"Pear","q2":"Green"}
        }),
    );
    assert_eq!(answered["reply"], "ok");
    assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "done");
    let first = resume(&mut peer, &thread)["turns"][0].clone();
    assert_eq!(first["requests"].as_array().unwrap().len(), 1);
    assert_eq!(first["requests"][0]["request"], question["request"]);
    assert_eq!(first["requests"][0]["subagent"], question["subagent"]);
    let row = &first["subagents"][0];
    assert_eq!(row["subagent"], question["subagent"]);
    assert_eq!(
        row["messages"][1],
        json!({"role":"answer","text":"Oak checked.","order":2})
    );
    let (_, turn) = send(&mut peer, Some(&thread), "again");
    let request = read_until(&mut peer, |v| v["event"] == "request");
    assert_eq!(request["turn"], turn);
    assert_eq!(request["title"], "Worker from an earlier turn · Print a word");
    assert!(request["subagent"].is_null());
    check_swarm_bridge(&dir, true);
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    assert_eq!(
        turn_events(&mut peer, &thread, turn).last().unwrap()["event"],
        "stopped"
    );
    let late = ask_lever(
        &mut peer,
        json!({"op":"answer","thread":thread,"request":request["request"],"answer":"once"}),
    );
    assert_eq!(late["code"], "no-request");
    check_swarm_bridge(&dir, false);
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["turns"][0], first);
    assert!(saved["turns"][1]["subagents"].as_array().is_none_or(Vec::is_empty));
    let requests = saved["turns"][1]["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["request"], request["request"]);
    assert!(requests[0]["subagent"].is_null());
    assert_eq!(requests[0]["state"], "withdrawn");
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"tasks","thread":thread}))["tasks"],
        json!([])
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}
