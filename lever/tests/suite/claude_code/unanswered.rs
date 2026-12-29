use super::*;

fn api_retry(attempt: u64, status: Value, error: &str) -> Value {
    json!({"step":"emit","message":{"type":"system","subtype":"api_retry","attempt":attempt,"max_retries":10,
        "retry_delay_ms":500,"error_status":status,"error":error}})
}

fn api_error(text: &str, fields: &Value) -> [Value; 2] {
    let mut said = json!({"type":"assistant","parent_tool_use_id":null,"is_api_error_message":true,
        "message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":text}]}});
    let mut result = json!({"subtype":"success","is_error":true,"terminal_reason":"api_error","result":text});
    for (name, value) in fields.as_object().unwrap() {
        said[name] = value.clone();
        if name != "error" {
            result[name] = value.clone();
        }
    }
    [
        json!({"step":"emit","message":said}),
        json!({"step":"end_with","result":result}),
    ]
}

fn ended(steps: &Value) -> (Value, Value) {
    let dir = TempDir::new();
    let config = dir.0.join("claude-cfg");
    write_stub_account(&config, "person@example.org");
    let script = common::write_script(&dir.0, &json!({"default_steps":steps}));
    let instance = claude_instance_json("claude-code", "Claude Code", &script, None, Some(&config));
    let settings = write_claude_settings(&dir.0, json!([instance]));
    let args = ["--settings".into(), settings.to_str().unwrap().into()];
    let lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &args, &[]);
    let mut person = handshake(&lever.person);
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "hello", &dir.0);
    let events = turn_events(&mut person, &thread, turn);
    let record = resume(&mut person, &thread);
    (events.last().unwrap().clone(), record["turns"][0].clone())
}

#[test]
fn usage_limit_reset_uses_only_a_rejected_claude_subscription_limit() {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let [said, result] = api_error("Try later", &json!({"error":"rate_limit","api_error_status":429}));
    for (status, time, cause, reset) in [
        ("rejected", json!(at), "usage-limit", json!(at)),
        ("rejected", Value::Null, "usage-limit", Value::Null),
        ("rejected", json!(at * 1000), "usage-limit", Value::Null),
        ("allowed_warning", json!(at), "rate-limited", Value::Null),
        ("allowed", json!(at), "rate-limited", Value::Null),
    ] {
        let event = json!({"step":"session_event","message":{"type":"rate_limit_event",
            "rate_limit_info":{"status":status,"rateLimitType":"five_hour","resetsAt":time}}});
        let (end, turn) = ended(&json!([event, said, result]));
        assert_eq!(end["failure"]["cause"], cause, "{end}");
        assert_eq!(end["failure"]["resets_at"], reset, "{end}");
        assert_eq!(turn["failure"], end["failure"]);
    }
}

#[test]
fn usage_limit_claude_keeps_a_recurring_job_in_the_session_that_reached_its_limit() {
    let dir = TempDir::new();
    let at = scheduled::later() + 3600;
    let [said, result] = api_error("Try later", &json!({"error":"rate_limit","api_error_status":429}));
    let rejected = json!({"step":"session_event","message":{"type":"rate_limit_event",
        "rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","resetsAt":at}}});
    let fixture = dir.0.join("fixture");
    std::fs::create_dir_all(&fixture).unwrap();
    let (_lever, mut peer) = configured_parent_in(
        &dir.0,
        json!({"version":"2.1.354","rules":[
            {"contains":"Schedule a review","steps":[scheduled::cron("a1b2c3d4",scheduled::later())]},
            {"contains":"Find the index","steps":[rejected,said,result]}
        ]}),
        &fixture,
        &[],
        &[],
    );
    let project = dir.0.join("book");
    std::fs::create_dir(&project).unwrap();
    let (thread, turn) = send_to(&mut peer, None, Some("claude-code"), "Schedule a review", &project);
    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");
    let waits = json!({"op":"waits","thread":thread});
    let scheduled = call(&mut peer, waits.clone())["waits"].clone();
    assert_eq!(scheduled[0]["on"], "session", "{scheduled}");
    let (_, turn) = send_to(
        &mut peer,
        Some(&thread),
        Some("claude-code"),
        "Find the index",
        &project,
    );
    let events = turn_events(&mut peer, &thread, turn);
    let end = events.last().unwrap();
    assert_eq!(end["failure"]["cause"], "usage-limit", "{end}");
    assert_eq!(end["failure"]["resets_at"], at);
    assert!(end["retry"].is_object(), "{end}");
    assert_eq!(call(&mut peer, waits.clone())["waits"], scheduled);
    let request = json!({"op":"send","thread":thread,"retry":{"turn":turn,"at":at}});
    let original = dir.0.join("original");
    std::fs::rename(&project, &original).unwrap();
    std::fs::create_dir(&project).unwrap();
    let refused = call(&mut peer, request.clone());
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(call(&mut peer, waits.clone())["waits"], scheduled);
    std::fs::remove_dir(&project).unwrap();
    std::fs::rename(&original, &project).unwrap();
    let reply = call(&mut peer, request);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let listed = call(&mut peer, waits);
    let jobs = listed["waits"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{listed}");
    assert!(jobs.contains(&scheduled[0]), "{listed}");
    assert!(jobs.iter().any(|wait| wait["retry_turn"] == turn && wait["next"] == at));
}

#[test]
fn usage_limit_reset_tracks_only_the_current_claude_session_and_its_latest_status() {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let [said, result] = api_error("Try later", &json!({"error":"rate_limit","api_error_status":429}));
    let rejected = json!({"type":"rate_limit_event","rate_limit_info":{
        "status":"rejected","rateLimitType":"overage","overageStatus":"rejected","overageResetsAt":at
    }});
    for field in ["agent_id", "session_id", "parent_tool_use_id"] {
        let mut other = rejected.clone();
        other[field] = json!("other");
        let (end, _) = ended(&json!([{"step":"emit","message":other},said,result]));
        assert_eq!(end["failure"]["cause"], "rate-limited", "{end}");
        assert!(end["failure"]["resets_at"].is_null());
    }
    let event = json!({"step":"emit","message":rejected});
    let (end, _) = ended(&json!([event, said, result]));
    assert_eq!(end["failure"]["resets_at"], at, "{end}");
    let allowed = json!({"step":"emit","message":{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}});
    let (end, _) = ended(&json!([event, allowed, said, result]));
    assert_eq!(end["failure"]["cause"], "rate-limited", "{end}");
    assert!(end["failure"]["resets_at"].is_null());
}

#[test]
fn claude_stops_trying_after_a_few_seconds_without_a_network() {
    let mut steps: Vec<Value> = (1..=5).map(|n| api_retry(n, Value::Null, "unknown")).collect();
    steps.push(json!({"step":"sleep_ms","ms":60_000}));
    let (end, turn) = ended(&json!(steps));
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["failure"]["cause"], "unreachable", "{end}");
    assert_eq!(turn["answer"], "");
    assert_eq!(end["retry"], json!({}));

    let mut steps: Vec<Value> = (1..=5).map(|n| api_retry(n, json!(500), "server_error")).collect();
    steps.push(json!({"step":"text","text":"Back again","stream":false}));
    let (end, turn) = ended(&json!(steps));
    assert_eq!(
        end["event"], "done",
        "a busy server is Claude Code's to wait for: {end}"
    );
    assert_eq!(turn["answer"], "Back again");
}

#[test]
fn an_answer_after_claude_gave_up_forgets_the_network_as_the_cause() {
    let answered_late = |last: Option<Value>, result: Value| {
        let mut sent: Vec<Value> = (1..=5)
            .map(|n| api_retry(n, Value::Null, "unknown")["message"].clone())
            .collect();
        sent.push(
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Back again"}]}}),
        );
        sent.extend(last);
        ended(&json!([{"step":"end_with","result":result},{"step":"emit","message":sent}]))
    };
    let limit = json!({"error":"rate_limit","api_error_status":429,"api_error_type":"rate_limit_error"});
    let [said, result] = api_error("API Error: Request rejected (429)", &limit);
    let (end, turn) = answered_late(Some(said["message"].clone()), result["result"].clone());
    assert_eq!(turn["answer"], "Back again", "{turn}");
    assert_eq!(end["failure"]["cause"], "rate-limited", "{end}");
    assert_eq!(end["message"], "API Error: Request rejected (429)");

    let cut = json!({"subtype":"error_during_execution","is_error":true,"errors":["[ede_diagnostic] aborted"]});
    let (end, _) = answered_late(Some(said["message"].clone()), cut.clone());
    assert_eq!(
        end["failure"]["cause"], "rate-limited",
        "the newest trouble is the cause: {end}"
    );
    let mut named = cut.clone();
    named["api_error_status"] = json!(429);
    let (end, _) = answered_late(None, named);
    assert_eq!(end["failure"]["cause"], "rate-limited", "{end}");
    let (end, _) = answered_late(None, cut);
    assert_eq!(end["event"], "failed", "{end}");
    assert!(end.get("failure").is_none(), "{end}");
    assert_eq!(
        end["message"],
        "Lever ended this turn after Claude Code tried too many times to reach its Model."
    );
}

#[test]
fn half_a_reply_claude_code_hands_over_when_lever_interrupts_it_is_not_an_answer() {
    let half = json!({"type":"assistant","message":{"id":"msg_cut_m","type":"message","role":"assistant",
        "model":"claude-opus-5-5","content":[{"type":"text","text":"Half an answer","citations":null}],
        "stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1},"context_management":null},
        "parent_tool_use_id":null,"timestamp":"2026-12-23T17:55:30.273Z","aborted":true});
    let cut = json!({"subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming",
        "errors":["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null"]});
    let stream =
        |event: Value| json!({"type":"stream_event","event":event,"parent_tool_use_id":null,"api_message_id":"m"});
    let begun = [
        stream(json!({"type":"message_start","message":{"id":"m","type":"message","role":"assistant","content":[]}})),
        stream(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})),
        stream(json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Half an answer"}})),
        stream(json!({"type":"content_block_stop","index":0})),
        stream(json!({"type":"message_stop"})),
    ];
    let mut steps = vec![json!({"step":"emit","message":begun})];
    steps.extend((1..=5).map(|n| api_retry(n, Value::Null, "unknown")));
    steps.push(json!({"step":"emit","message":half}));
    steps.push(json!({"step":"end_with","result":cut}));
    let (end, turn) = ended(&json!(steps));
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["failure"]["cause"], "unreachable", "{end}");
    assert_eq!(
        end["retry"]["ask"],
        "This turn had begun its reply. Retry starts it over."
    );
    assert_eq!(turn["answer"], "Half an answer", "it is said once: {turn}");
}

#[test]
fn what_claude_code_reports_becomes_the_cause_and_is_never_taken_for_the_reply() {
    for (text, fields, cause) in [
        (
            "Not logged in · Please run /login",
            json!({"error":"authentication_failed","api_error":"no_credential"}),
            json!("not-signed-in"),
        ),
        (
            "Invalid API key · Fix external API key",
            json!({"error":"authentication_failed","api_error_status":401,"api_error_type":"authentication_error"}),
            json!("not-signed-in"),
        ),
        (
            "API Error: Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED)",
            json!({"error":"server_error","api_error":"connection_failed"}),
            json!("unreachable"),
        ),
        (
            "API Error: Request rejected (429)",
            json!({"error":"rate_limit","api_error_status":429,"api_error_type":"rate_limit_error"}),
            json!("rate-limited"),
        ),
        (
            "Credit balance is too low",
            json!({"error":"billing_error","api_error_status":400,"api_error_type":"invalid_request_error"}),
            json!("usage-limit"),
        ),
        (
            "There's an issue with the selected model",
            json!({"error":"model_not_found","api_error_status":404,"api_error_type":"not_found_error"}),
            json!("model-unavailable"),
        ),
        (
            "API Error: 403 Your account does not have access.",
            json!({"error":"authentication_failed","api_error_status":403,"api_error":"request_forbidden"}),
            Value::Null,
        ),
    ] {
        let (end, turn) = ended(&json!(api_error(text, &fields)));
        assert_eq!(end["event"], "failed", "{end}");
        assert_eq!(end["message"], text);
        assert_eq!(end["failure"]["cause"], cause, "{end}");
        assert_eq!(turn["answer"], "", "{turn}");
        assert_eq!(end["retry"], json!({}), "{end}");
    }
}

fn startup(reason: &str) -> Value {
    json!({"version":"2.1.358","startup_result":{
        "type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,
        "session_id":"internal-session","startup_failure_reason":reason,
        "errors":["  ", "Private startup detail for internal-session", "What to do next"]}})
}

#[test]
fn claude_startup_refusals_reach_both_clients_and_only_the_advice_reaches_the_parent() {
    for (reason, advice) in [
        ("config_file_invalid", "Fix the file"),
        ("org_config_required_unavailable", "required settings"),
        ("org_config_refused", "refused"),
        ("org_signin_ended", "Sign in again"),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer) = configured_parent_with_args(
            &dir.0,
            json!({"version":"2.1.358"}),
            &["--start-again-ms".into(), "20".into()],
        );
        let cwd = dir.0.join("work");
        std::fs::create_dir(&cwd).unwrap();
        let parent = start_delegate_parent(&mut peer, &cwd);
        common::write_script(&dir.0, &startup(reason));
        let mut drawer = handshake(&lever.surface);
        for access in ["parent", "files-only"] {
            let receipt = give_with_access(&mut peer, &parent, access, access);
            let child = receipt["tasks"][0]["child"].as_str().unwrap();
            let event = read_until(&mut peer, |v| {
                v["event"] == "task" && v["task"]["child"]["thread"] == child && v["task"]["ended"].is_number()
            });
            let task = &event["task"];
            assert_eq!(task["state"], "failed", "{task}");
            assert!(task["retry"].is_null(), "{task}");
            let summary = task["error"].as_str().unwrap();
            assert!(summary.contains(advice), "{reason} {summary}");
            assert!(!task.to_string().contains("Private startup detail"), "{task}");
            let turn = resume(&mut drawer, child)["turns"][0].clone();
            assert_eq!(turn["state"], "failed", "{turn}");
            let error = turn["error"].as_str().unwrap();
            assert_eq!(error.lines().next(), Some(summary));
            assert!(
                error.contains("Private startup detail") && error.contains("What to do next"),
                "{error}"
            );
            assert!(!error.contains("internal-session"));
            assert_eq!(resume(&mut peer, child)["turns"][0]["error"], error);
        }
        let starts = live_log_entries(&dir.0.join("log"))
            .iter()
            .filter(|entry| entry["event"] == "spawn" && entry["no_session_persistence"] == false)
            .count();
        assert_eq!(starts, 3, "{reason}");
        let terminal = std::process::Command::new(common::built_example("terminal-client"))
            .env("CROWBAR_LEVER_SOCKET", &lever.person)
            .args(["--harness", "claude-code", "Check the count"])
            .current_dir(&cwd)
            .output()
            .unwrap();
        let error = String::from_utf8(terminal.stderr).unwrap();
        assert!(!terminal.status.success());
        assert!(
            error.contains(advice) && error.contains("Private startup detail"),
            "{error}"
        );
        assert!(!error.contains("internal-session"));
    }
}

#[test]
fn a_helpers_result_cannot_pass_for_a_read_only_sessions_startup_failure() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut script = startup("worktree_unverified");
    script["startup_result"]["parent_tool_use_id"] = json!("other-call");
    common::write_script(&dir.0, &script);
    give_limited(&mut peer, &parent, "unexpected");
    let update = read_until(&mut peer, |v| {
        v["event"] == "task" && (v["task"]["retry"].is_object() || v["task"]["ended"].is_number())
    });
    let task = &update["task"];
    assert_eq!(task["state"], "failed", "{task}");
    assert!(task["retry"].is_null(), "{task}");
    assert!(task["error"].as_str().unwrap().contains("started a helper"), "{task}");
}

#[test]
fn claude_starts_a_delegate_again_when_a_startup_failure_can_pass() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut script = startup("worktree_unverified");
    script["startup_stderr"] = json!("Waiting for the working folder");
    common::write_script(&dir.0, &script);
    let receipt = give_with_access(&mut peer, &parent, "again", "parent");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let wait = read_until(&mut peer, |v| {
        v["event"] == "task" && (v["task"]["retry"]["state"] == "waiting" || v["task"]["ended"].is_number())
    });
    assert_eq!(wait["task"]["retry"]["state"], "waiting", "{wait}");
    common::write_script(&dir.0, &json!({"version":"2.1.358"}));
    let end = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(end["task"]["state"], "done", "{end}");
    assert_eq!(end["task"]["retry"]["attempt"], 2, "{end}");
    assert!(!end["task"].to_string().contains("Waiting for the working folder"));
    let first = &resume(&mut peer, child)["turns"][0];
    assert_eq!(
        first["notes"][0]["text"], "The harness ended. The last it wrote:\nWaiting for the working folder",
        "{first}"
    );
}

#[test]
fn the_parent_hears_why_claude_code_refused_a_task_the_person_sent_again() {
    let dir = TempDir::new();
    let ok = json!({"version":"2.1.358"});
    let (mut lever, mut peer, parent) = parent_with_script(&dir.0, ok.clone());
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.358","default_steps":[
            {"step":"text","text":"Working."},{"step":"sleep_ms","ms":60000}
        ]}),
    );
    let receipt = give_limited(&mut peer, &parent, "work");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while !resume(&mut peer, child)["turns"][0]["answer"]
        .as_str()
        .unwrap()
        .contains("Working.")
    {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(25));
    }
    lever.kill_and_wait();

    let (_lever, mut peer) = configured_parent(&dir.0, ok);
    call(&mut peer, json!({"op":"models","instance":"claude-code"}));
    let row = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
    assert_eq!(row["recovery"]["state"], "uncertain");
    common::write_script(&dir.0, &startup("config_file_invalid"));
    let reply = call(
        &mut peer,
        json!({"op":"recover-tasks","thread":parent,"group":row["group"],
        "revision":row["recovery"]["revision"],"action":{"kind":"send-again","task":row["id"]}}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
    let until = std::time::Instant::now() + Duration::from_secs(10);
    let task = loop {
        let task = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
        if task["state"] == "failed" {
            break task;
        }
        assert!(std::time::Instant::now() < until, "{task}");
        std::thread::sleep(Duration::from_millis(25));
    };
    let turns = resume(&mut peer, child)["turns"].clone();
    let error = turns.as_array().unwrap().last().unwrap()["error"].as_str().unwrap();
    assert!(
        error.contains("Fix the file") && error.contains("Private startup detail"),
        "{error}"
    );
    assert_eq!(task["error"], error.lines().next().unwrap());
    assert!(task["retry"].is_null());
}

#[test]
fn the_parent_hears_why_a_delegate_could_not_start_after_its_own_task_ended() {
    let dir = TempDir::new();
    let (lever, mut peer) = configured_parent_with_args(
        &dir.0,
        json!({"version":"2.1.358"}),
        &[
            "--idle-timeout-ms".into(),
            "300".into(),
            "--start-again-ms".into(),
            "20".into(),
        ],
    );
    let cwd = dir.0.join("work");
    std::fs::create_dir(&cwd).unwrap();
    let parent = start_delegate_parent(&mut peer, &cwd);
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.358","default_steps":[
            {"step":"text","text":"Working."},{"step":"await_steer","timeout_ms":60000}
        ]}),
    );
    let give = |peer: &mut UnixStream, owner: &str, key: &str| {
        let receipt = give_with_access(peer, owner, key, "parent");
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        common::wait_until("the child to begin work", || {
            resume(peer, child)["turns"][0]["answer"] == "Working."
        });
        child.to_owned()
    };
    let child = give(&mut peer, &parent, "whole");
    let helper = give(&mut peer, &child, "part");
    steer(&mut peer, &child, "Wait for the helper.");
    common::wait_until("the delegate to go idle", || {
        lever
            .log_text()
            .lines()
            .any(|line| line.contains("stopped ") && line.contains(&child))
    });
    common::write_script(&dir.0, &startup("config_file_invalid"));
    steer(&mut peer, &helper, "Report the result.");
    common::wait_until("the parent to get the failure", || {
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][0]["ended"].is_number()
    });
    let task = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
    assert_eq!(task["state"], "failed", "{task}");
    assert!(task["retry"].is_null(), "{task}");
    let turns = resume(&mut peer, &child)["turns"].clone();
    assert_eq!(turns.as_array().unwrap().len(), 2, "{turns}");
    let error = turns[1]["error"].as_str().unwrap();
    assert!(
        error.contains("Fix the file") && error.contains("Private startup detail"),
        "{error}"
    );
    assert_eq!(task["error"], error.lines().next().unwrap());
    assert!(!task.to_string().contains("Private startup detail"));
}

#[test]
fn usage_limit_repeated_claude_refusals_keep_only_the_same_sessions_unexpired_rejection() {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let [said, result] = api_error("Try later", &json!({"error":"rate_limit","api_error_status":429}));
    let rejected = json!({"step":"session_event","message":{"type":"rate_limit_event",
        "rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","resetsAt":at}}});
    let allowed = json!({"step":"session_event","message":{"type":"rate_limit_event",
        "rate_limit_info":{"status":"allowed"}}});
    let rules = json!([
        {"contains":"start","steps":[rejected,said,result]},
        {"contains":"released","steps":[allowed,said,result]},
        {"contains":"answered","steps":[{"step":"text","text":"Ready"}]},
        {"contains":"refused","steps":[said,result]}
    ]);
    for change in ["none", "answered", "released", "model"] {
        let dir = TempDir::new();
        let (_lever, mut person, thread, turn) = own_turns::configured(&dir.0, &json!({"rules":rules}), &[]);
        let initial = turn_events(&mut person, &thread, turn);
        assert_eq!(initial.last().unwrap()["failure"]["resets_at"], at, "{initial:?}");
        let send = |person: &mut UnixStream, text: &str| {
            let (_, turn) = send_to(person, Some(&thread), None, text, &dir.0);
            turn_events(person, &thread, turn).pop().unwrap()
        };
        match change {
            "released" => assert_eq!(send(&mut person, change)["failure"]["cause"], "rate-limited"),
            "answered" => assert_eq!(send(&mut person, change)["event"], "done"),
            "model" => {
                write_frame(&mut person, &json!({"op":"set-model","thread":thread,"model":"haiku"})).unwrap();
                let chosen = read_until(&mut person, |f| f.get("reply").is_some());
                assert_eq!(chosen["reply"], "model-set", "{chosen}");
            }
            _ => {}
        }
        let next = send(&mut person, "refused");
        let (cause, reset) = if change == "none" {
            ("usage-limit", json!(at))
        } else {
            ("rate-limited", Value::Null)
        };
        assert_eq!(next["failure"]["cause"], cause, "{change}: {next}");
        assert_eq!(next["failure"]["resets_at"], reset, "{change}: {next}");
    }
}

#[test]
fn usage_limit_plain_retry_keeps_an_unchecked_queue_and_a_recurring_job() {
    let dir = TempDir::new();
    let at = scheduled::later() + 3600;
    let [said, result] = api_error("Try later", &json!({"error":"rate_limit","api_error_status":429}));
    let rejected = json!({"step":"session_event","message":{"type":"rate_limit_event",
        "rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","resetsAt":at}}});
    let (_lever, mut peer, parent) = parent_with_script(
        &dir.0,
        json!({"version":"2.1.354","rules":[
            {"contains":"Parent only","steps":[scheduled::cron("a1b2c3d4",scheduled::later())]},
            {"contains":"Find the index","steps":[{"step":"sleep_ms","ms":900},rejected,said,result]}
        ]}),
    );
    let waits = json!({"op":"waits","thread":parent});
    let scheduled = call(&mut peer, waits.clone())["waits"].clone();
    assert_eq!(scheduled[0]["on"], "session", "{scheduled}");
    let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"Find the index"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    let queued = call(
        &mut peer,
        json!({"op":"send","thread":parent,"text":"Read the reports",
        "delegate":{"kind":"exact","instance":"claude-code","model":"sonnet","effort":"high","access":"files-only"}}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let end = turn_events(&mut peer, &parent, 2).pop().unwrap();
    assert_eq!(end["failure"]["cause"], "usage-limit", "{end}");
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"retry":{"turn":2,"repeat":true}}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    let end = turn_events(&mut peer, &parent, 3).pop().unwrap();
    assert_eq!(end["failure"]["cause"], "usage-limit", "{end}");
    assert_eq!(call(&mut peer, waits)["waits"], scheduled);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"][2]["message"], "Find the index");
    assert_eq!(record["turns"][1]["queued"][0]["state"], "queued", "{record}");
}
