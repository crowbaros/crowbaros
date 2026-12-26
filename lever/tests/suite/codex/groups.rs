pub(super) mod copies;
mod discussion;
mod handoff;
mod notices;
mod order;
mod recovery;
mod starts;

use super::*;

fn give(key: &str, briefs: &[&str]) -> Value {
    let assignments: Vec<_> = briefs
        .iter()
        .map(|brief| bridge_assignment(key, brief)["arguments"]["assignments"][0].clone())
        .collect();
    json!({"name":"delegate","arguments":{"key":key,"report":"group","assignments":assignments}})
}

fn group(peer: &mut UnixStream, path: &Path, parent: &str, briefs: &[&str]) -> (u64, Value) {
    let n = send_calls(path, peer, parent, json!([give("inspect", briefs)]));
    let result = tool_results(peer, parent, n);
    let receipt = &result["replies"][0];
    assert_eq!(
        receipt["tasks"].as_array().map(Vec::len),
        Some(briefs.len()),
        "{receipt}"
    );
    (n, receipt.clone())
}

fn store(lever: &RunningLever) -> rusqlite::Connection {
    rusqlite::Connection::open(lever.database()).unwrap()
}

fn expect_delivery(db: &rusqlite::Connection, status: &str) {
    let actual: String = db
        .query_row("SELECT delivery FROM task_groups", [], |r| r.get(0))
        .unwrap();
    assert_eq!(actual, status);
}

pub(super) fn report(peer: &mut UnixStream, parent: &str, n: u64) -> Vec<Value> {
    let events = turn_events(peer, parent, n + 1);
    assert_eq!(text_of(&events), "answered");
    let message = events
        .iter()
        .find(|e| e["event"] == "message" && e["origin"] == "task-result")
        .unwrap();
    let prompt = message["text"].as_str().unwrap();
    serde_json::from_str(prompt.lines().last().unwrap()).unwrap()
}

#[test]
fn access_requirements_refuse_only_the_incompatible_members() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut missing = give("missing", &["Withheld"]);
    missing["arguments"]["assignments"][0]["access"] = json!("commands-with-scratch");
    let mut mixed = give("mixed", &["Withheld", "Review fixture"]);
    mixed["arguments"]["assignments"][0]["access"] = json!("files-only");
    mixed["arguments"]["assignments"][1]["access"] = json!("commands");
    let mut different = mixed.clone();
    different["arguments"]["assignments"][0]["access"] = json!("commands");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([missing, mixed, mixed, different]));
    let result = tool_results(&mut peer, &parent, n);
    let replies = &result["replies"];
    let error = replies[0]["error"].as_str().unwrap();
    assert!(error.contains("scratch") && !error.contains("fixture"), "{error}");
    let tasks = &replies[1]["tasks"];
    assert!(tasks[0]["refusal"].as_str().unwrap().contains("commands"));
    assert!(tasks[0]["child"].is_null());
    assert!(tasks[1]["child"].is_string());
    assert_eq!(replies[1], replies[2]);
    assert!(replies[3]["error"].is_string());
    let _ = report(&mut peer, &parent, n);
    let db = store(&lever);
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM tasks WHERE child_thread IS NOT NULL AND limited_to='commands'",
            [],
            |r| { r.get::<_, i64>(0) }
        )
        .unwrap(),
        1
    );
    let history = resume(&mut peer, &parent);
    let saved = &history["turns"][n as usize - 1]["tasks"];
    assert_eq!(saved[0]["state"], "refused");
    assert_eq!(saved[0].get("mode"), None, "{history}");
    assert_eq!(saved[1]["state"], "done");
    assert_eq!(saved[1]["access"], "commands");
}

#[test]
fn unavailable_delegation_keeps_harness_and_parent_details_out_of_tool_results() {
    let dir = TempDir::new();
    let mut spare = codex_instance("inactive-harness", "Inactive Harness", &dir.0.join("inactive"));
    spare["enabled"] = json!(false);
    let (lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![spare]);
    let mut missing = give("missing", &["Check"]);
    missing["arguments"]["assignments"][0]["instance"] = json!("inactive-harness");
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            {"name":"delegate_targets","arguments":{"instance":"inactive-harness"}},
            {"name":"delegate_targets","arguments":{"instance":"/example/private/profile"}},
            missing
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    assert_eq!(
        result["replies"],
        json!([
            {"targets":[],"message": NO_HARNESS},
            {"error": NO_HARNESS},
            {"error": NO_HARNESS}
        ])
    );
    assert_eq!(
        store(&lever)
            .query_row("SELECT COUNT(*) FROM task_groups", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(!dir.0.join("review-opened").exists());
}

fn capacity_with(active: usize) -> Value {
    json!({"limit":3,"active":active,"available":3-active,
           "branch":{"limit":8,"active":active},"level":0,"levels":3})
}

#[test]
fn a_harness_whose_models_are_unread_takes_work_after_the_agent_does_what_it_is_told() {
    let dir = TempDir::new();
    let [home, folder] = ["other", "work"].map(|name| dir.0.join(name));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(home.join("workspace"), "example").unwrap();
    let (_lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![codex_instance("other", "Other", &home)], &folder);
    let only = json!({"name":"delegate_targets","arguments":{"instance":"other"}});
    let every = json!({"name":"delegate_targets","arguments":{}});
    let work = |key: &str, instances: &[&str]| {
        let mut request = give(key, &vec!["Look"; instances.len()]);
        for (at, instance) in instances.iter().enumerate() {
            request["arguments"]["assignments"][at]["instance"] = json!(instance);
        }
        request
    };
    let read = json!({"name":"list_harnesses","arguments":{"instance":"other"}});
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            only,
            every,
            work("alone", &["other"]),
            work("both", &["fixture", "other"]),
            read,
            only,
            work("again", &["other"])
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    let replies = result["replies"].as_array().unwrap();
    let advice =
        "Lever hasn’t read the Models for this folder. Call list_harnesses with the instance you want, then ask again.";
    assert_eq!(replies[0], json!({"targets":[],"message":advice}));
    let other = |targets: &Value| {
        let targets = targets["targets"].as_array().unwrap();
        targets
            .iter()
            .find(|target| target["instance"] == "other")
            .unwrap()
            .clone()
    };
    let unread = other(&replies[1]);
    assert_eq!(
        (&unread["status"], &unread["detail"]),
        (&json!("catalog-unknown"), &json!(advice))
    );
    assert_eq!(replies[2], json!({"error":advice}));
    assert!(replies[3]["tasks"][0]["child"].is_string(), "{result}");
    assert_eq!(replies[3]["tasks"][1]["refusal"], advice, "{result}");
    let ready = other(&replies[5]);
    assert_eq!(ready["status"], "available", "{result}");
    assert!(ready.get("detail").is_none(), "{result}");
    assert!(replies[6]["tasks"][0]["child"].is_string(), "{result}");
}

#[test]
fn targets_show_only_this_parents_capacity_across_groups_and_instances() {
    let dir = TempDir::new();
    let mut spare = codex_instance("spare", "Spare", &dir.0.join("spare"));
    spare["enabled"] = json!(false);
    let (lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![spare]);
    let mut other = handshake(&lever.person);
    let (foreign, n) = send(&mut other, None, "Another parent");
    turn_events(&mut other, &foreign, n);
    let private = call(&mut other, limited_task(&foreign, "private", "wait"));
    assert_eq!(private["reply"], "delegated", "{private}");

    let targets = json!({"name":"delegate_targets","arguments":{}});
    let filtered = json!({"name":"delegate_targets","arguments":{"instance":"spare"}});
    let available = json!({"name":"delegate_targets","arguments":{"instance":"fixture"}});
    let forged = json!({"name":"delegate_targets","arguments":{"thread":foreign}});
    let asked = bridge_assignment("question", "wait");
    let pair = give("pair", &["wait", "wait"]);
    let extra = bridge_assignment("full", "wait");
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            targets, asked, filtered, available, pair, targets, asked, pair, extra, forged
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    let replies = result["replies"].as_array().unwrap();
    let [
        empty,
        question,
        unavailable,
        partial,
        group,
        full,
        retry,
        group_retry,
        overflow,
        denied,
    ] = replies.as_slice()
    else {
        panic!("Missing review tool reply: {result}");
    };
    assert_eq!(denied, &json!({"error":"Give an optional harness instance."}));
    let target = &partial["targets"][0];
    assert_eq!(
        (&target["access"], &target["mode"]),
        (&json!("parent"), &json!("unrestricted")),
        "{target}"
    );
    assert_eq!(
        (&target["messages"], &target["read_only"]["access"]),
        (&json!(true), &json!(["commands"])),
        "{target}"
    );
    let all = call(&mut peer, json!({"op":"delegate-targets","thread":parent}));
    let one = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":"spare"}),
    );
    let fixture_only = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":"fixture"}),
    );
    assert_eq!(one["targets"][0]["status"], "off", "{one}");
    assert!(
        full["targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["instance"] == "fixture" && t["status"] == "available")
    );
    assert_eq!(unavailable, &json!({"targets":[],"message": NO_HARNESS}));
    assert!(one.get("capacity").is_none());
    for (reply, active, current) in [(empty, 0, &all), (partial, 1, &fixture_only), (full, 3, &all)] {
        assert_eq!(current["capacity"], capacity_with(3));
        let mut expected = current.clone();
        expected["capacity"] = capacity_with(active);
        let decoded: crowbar_protocol::lever::Reply = serde_json::from_value(reply.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
        assert_eq!(reply, &expected);
    }
    assert_eq!(question["reply"], "delegated");
    assert_eq!(group["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(retry, question);
    assert_eq!(group_retry, group);
    let error = overflow["error"].as_str().unwrap();
    assert!(error.contains("0 of 3") && error.contains("follow-up"), "{error}");
    assert_eq!(call(&mut other, json!({"op":"stop","thread":foreign}))["reply"], "ok");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn targets_reserve_no_places_while_a_group_waits_for_confirmation() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut person = handshake(&lever.person);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(call(&mut person, settings)["reply"], "ok");
    let targets = json!({"name":"delegate_targets","arguments":{}});
    let three = give("inspect", &["One", "Two", "Three"]);
    let n = send_calls(&dir.0, &mut peer, &parent, json!([targets, three, targets]));
    let request = read_until(&mut peer, |event| event["event"] == "request");
    assert_eq!(request["state"], "waiting", "{request}");
    let working = call(&mut person, limited_task(&parent, "another", "wait"));
    assert_eq!(working["reply"], "delegated", "{working}");
    let yes = json!({"op":"answer","thread":parent,"request":request["request"],"answer":"once"});
    assert_eq!(call(&mut person, yes)["reply"], "ok");
    let results = tool_results(&mut peer, &parent, n);
    let replies = &results["replies"];
    assert_eq!(replies[0]["capacity"]["available"], 3);
    let error = replies[1]["error"].as_str().unwrap();
    assert!(error.contains("needs 3 places"), "{error}");
    assert!(error.contains("2 of 3") && error.contains("follow-up"), "{error}");
    assert_eq!(replies[2]["capacity"]["available"], 2);
    let db = store(&lever);
    for (table, count) in [("threads", 2), ("task_groups", 1), ("tasks", 1)] {
        let actual: i64 = db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(actual, count, "{table}");
    }
    assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn targets_reclaim_a_place_after_completion_and_after_promotion() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["part 1", "part 2"]);
    let members = &receipt["tasks"];
    let capacity = |peer: &mut UnixStream| {
        let targets = json!({"name":"delegate_targets","arguments":{}});
        let n = send_calls(&dir.0, peer, &parent, json!([targets]));
        tool_results(peer, &parent, n)["replies"][0]["capacity"].clone()
    };
    crate::common::wait_until("two running reviews", || {
        dir.0.join("ready-1").exists() && dir.0.join("ready-2").exists()
    });
    assert_eq!(capacity(&mut peer), capacity_with(2));
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(task_ended(&mut peer, &members[0])["state"], "done");
    assert_eq!(capacity(&mut peer), capacity_with(1));
    let promote = json!({"op":"promote","thread":members[1]["child"],"task":members[1]["task"]});
    assert_eq!(call(&mut peer, promote)["reply"], "ok");
    assert_eq!(capacity(&mut peer), capacity_with(0));
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    assert_eq!(task_ended(&mut peer, &members[1])["state"], "done");
}

#[test]
fn a_retry_returns_the_same_ids_and_reverse_completion_yields_one_ordered_report() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let first = give("inspect", &["part 1", "part 2", "part 3"]);
    let other = give("inspect", &["part 3", "part 2", "part 1"]);
    let n = send_calls(&dir.0, &mut peer, &parent, json!([first, first, other]));
    let result = tool_results(&mut peer, &parent, n);
    let receipt = &result["replies"][0];
    assert_eq!(receipt["turn"], n, "{result}");
    assert_eq!(&result["replies"][1], receipt);
    assert!(result["replies"][2]["error"].is_string());
    let members = receipt["tasks"].as_array().unwrap();
    assert_eq!(members.len(), 3);
    let db = store(&lever);
    crate::common::wait_until("three independent reviews", || {
        (1..=3).all(|i| dir.0.join(format!("ready-{i}")).exists())
    });
    let last = call(&mut watcher, limited_task(&parent, "overflow", "Not a fourth child"));
    assert_eq!(last["code"], "refused", "{last}");
    for i in (1..=3).rev() {
        expect_delivery(&db, "collecting");
        std::fs::write(dir.0.join(format!("release-{i}")), "").unwrap();
        let member = &members[i - 1];
        let outcome = task_ended(&mut watcher, member);
        assert_eq!(outcome["position"], i - 1);
        assert_eq!(outcome["group"], receipt["group"]);
        assert_eq!(outcome["child"]["thread"], member["child"]);
        assert_eq!(outcome["state"], "done");
    }
    let results = report(&mut peer, &parent, n);
    assert_eq!(results.len(), 3);
    for (i, r) in results.iter().enumerate() {
        assert_eq!(r["answer"], format!("Finding {}", i + 1));
        assert_eq!(r["id"], members[i]["task"]);
    }
    expect_delivery(&db, "delivered");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap().lines().count(),
        3
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let history = call(&mut peer, json!({"op":"tasks","thread":parent}));
    assert_eq!(history["tasks"].as_array().unwrap().len(), 3);
    for (i, task) in history["tasks"].as_array().unwrap().iter().enumerate() {
        assert_eq!(task["id"], members[i]["task"]);
    }
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len() as u64, n + 1);
}

#[test]
fn an_unavailable_member_and_a_failed_session_keep_the_independent_answer() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut request = give("partial", &["Private review", "Withheld", "restart the harness"]);
    request["arguments"]["assignments"][1]["model"] = json!("unavailable");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request, request]));
    let result = tool_results(&mut peer, &parent, n);
    let receipt = &result["replies"][0];
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(3), "{receipt}");
    assert_eq!(&result["replies"][1], receipt);
    assert!(tasks[1]["child"].is_null());
    assert!(tasks[1]["refusal"].as_str().unwrap().contains("Model"));
    assert!(!receipt.to_string().contains("Withheld"));
    let mut person = handshake(&lever.person);
    crate::common::wait_until("the harness to exit and its sibling to answer", || {
        let group = recovery::tasks(&mut person, &parent);
        group[0]["state"] == "done" && group[2]["state"] == "interrupted"
    });
    let held = recovery::tasks(&mut person, &parent);
    assert_eq!(held[2]["recovery"]["state"], "uncertain");
    expect_delivery(&store(&lever), "held");
    let release = recovery::decision(&parent, &held[2], json!({"kind":"return-results"}));
    assert_eq!(call(&mut person, release)["reply"], "ok");
    let results = report(&mut peer, &parent, n);
    assert_eq!(results[0]["answer"], "Independent answer");
    assert_eq!(results[1]["state"], "refused");
    assert_eq!(results[1]["model"], "unavailable");
    assert!(results[1]["answer"].is_null());
    assert_eq!(results[2]["state"], "interrupted");
    assert!(results[2]["answer"].is_null());
    assert!(
        !std::fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Withheld")
    );
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_usage_limit_is_named_while_a_sibling_finishes_and_reports() {
    let dir = TempDir::new();
    let limit = json!({"message":"Private words from the provider","codexErrorInfo":"usageLimitExceeded",
        "additionalDetails":null,"misalignment":null});
    std::fs::write(dir.0.join("turn-error"), limit.to_string()).unwrap();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let (n, receipt) = group(&mut peer, &dir.0, &parent, &["refused by the Model", "part 1"]);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    crate::common::wait_until("the limited reviewer to fail", || {
        recovery::tasks(&mut watcher, &parent)[0]["state"] == "failed"
    });
    let tasks = recovery::tasks(&mut watcher, &parent);
    let named = tasks[0]["error"].as_str().unwrap();
    assert!(named.ends_with("has reached a usage limit."), "{named}");
    assert_eq!(tasks[1]["state"], "working");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let results = report(&mut peer, &parent, n);
    assert_eq!(results[0]["id"], receipt["tasks"][0]["task"]);
    assert_eq!(results[0]["error"], named);
    assert_eq!(results[0]["prompt_sent"], true);
    assert_eq!(results[0]["person_chose_target"], false);
    assert_eq!(results[1]["answer"], "Finding 1");
    let record = resume(&mut watcher, &parent);
    let message = record["turns"].as_array().unwrap().last().unwrap()["message"]
        .as_str()
        .unwrap();
    assert!(message.contains("what can still be done") && !message.contains("Private words"));
}

#[test]
fn a_harness_lost_after_an_act_is_uncertain_is_not_sent_again_and_shows_its_progress() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let (n, _) = group(&mut peer, &dir.0, &parent, &["lost command", "Private review"]);
    let mut person = handshake(&lever.person);
    crate::common::wait_until("the lost reviewer and its sibling", || {
        let group = recovery::tasks(&mut person, &parent);
        group[0]["state"] == "interrupted" && group[1]["state"] == "done"
    });
    let held = recovery::tasks(&mut person, &parent);
    assert_eq!(held[0]["recovery"]["state"], "uncertain", "{held}");
    expect_delivery(&store(&lever), "held");
    let resumed = recovery::decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut person, resumed)["code"], "refused");
    let release = recovery::decision(&parent, &held[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut person, release)["reply"], "ok");
    let results = report(&mut peer, &parent, n);
    assert_eq!(results[0]["state"], "interrupted");
    assert_eq!(results[0]["prompt_may_have_been_sent"], true);
    assert!(results[0]["partial"].as_str().unwrap().contains("cargo test"));
    assert_eq!(results[1]["answer"], "Independent answer");
    let mut sent: Vec<_> = std::fs::read_to_string(dir.0.join("reviews"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    sent.sort();
    assert_eq!(sent, ["Private review", "lost command"]);
}

#[test]
fn stopping_a_member_returns_its_outcome_and_stopping_the_parent_suppresses_the_group() {
    for parent_stop in [false, true] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let (n, receipt) = group(&mut peer, &dir.0, &parent, &["wait", "Private review", "wait"]);
        let db = store(&lever);
        crate::common::wait_until("one answer with two outstanding reviews", || {
            db.query_row("SELECT COUNT(*) FROM tasks WHERE state='done'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
                == 1
                && std::fs::read_to_string(dir.0.join("reviews")).is_ok_and(|text| text.lines().count() == 3)
        });
        let tasks = &receipt["tasks"];
        let mut other = handshake(&lever.person);
        let one = call(&mut other, json!({"op":"stop","thread":tasks[0]["child"]}));
        assert_eq!(one["reply"], "ok", "{one}");
        assert_eq!(task_ended(&mut peer, &tasks[0])["state"], "stopped");
        expect_delivery(&db, "collecting");
        let thread = if parent_stop {
            parent.as_str()
        } else {
            tasks[2]["child"].as_str().unwrap()
        };
        let last = call(&mut other, json!({"op":"stop","thread":thread}));
        assert_eq!(last["reply"], "ok", "{last}");
        assert_eq!(task_ended(&mut peer, &tasks[2])["state"], "stopped");
        if parent_stop {
            expect_delivery(&db, "suppressed");
            let info = resume(&mut other, &parent);
            assert_eq!(info["turns"].as_array().unwrap().len() as u64, n);
        } else {
            let results = report(&mut peer, &parent, n);
            assert_eq!(results[0]["state"], "stopped");
            assert_eq!(results[1]["answer"], "Independent answer");
            assert_eq!(results[2]["state"], "stopped");
            expect_delivery(&db, "delivered");
        }
    }
}

#[test]
fn invalid_requests_capacity_and_partial_storage_failures_never_launch_part_of_a_group() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let db = store(&lever);
    let mut missing = give("none", &["A", "B"]);
    missing["arguments"]["assignments"][0]["instance"] = json!("unknown");
    missing["arguments"]["assignments"][1]["effort"] = json!("unsupported");
    let bad = give("invalid", &["", "Other brief"]);
    let big = give("large", &["one", "two", "three", "four"]);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([missing, bad, big, give("empty", &[])]),
    );
    let replies = tool_results(&mut peer, &parent, n);
    for item in replies["replies"].as_array().unwrap() {
        assert!(item["error"].is_string(), "{replies}");
    }
    let reasons = replies["replies"][0]["error"].as_str().unwrap();
    assert_eq!(reasons, NO_HARNESS);
    for (field, value, reason) in [
        ("instance", "unknown", "no such harness"),
        ("effort", "unsupported", "effort is unavailable"),
    ] {
        let mut request = limited_task(&parent, field, "Check");
        request["assignments"][0][field] = json!(value);
        let refused = call(&mut peer, request);
        assert_eq!(refused["code"], "refused", "{refused}");
        let message = refused["message"].as_str().unwrap();
        assert!(
            message.contains(reason) && message.contains("Assignment 1 ("),
            "{message}"
        );
    }
    let valid = give("inspect", &["One", "Two", "Three"]);
    db.execute_batch(
        "CREATE TRIGGER prevent_second BEFORE INSERT ON tasks WHEN NEW.position=1
                     BEGIN SELECT raise(ABORT,'write failed'); END;",
    )
    .unwrap();
    let n = send_calls(&dir.0, &mut peer, &parent, json!([valid]));
    let blocked = tool_results(&mut peer, &parent, n);
    assert_eq!(
        blocked["replies"],
        json!([{"error":"Lever could not read or save this request. Try again later."}])
    );
    db.execute_batch("DROP TRIGGER prevent_second").unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM task_groups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(!dir.0.join("review-opened").exists());
    let working = call(&mut peer, limited_task(&parent, "working", "wait"));
    assert_eq!(working["reply"], "delegated");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([valid]));
    let full = tool_results(&mut peer, &parent, n);
    assert!(full["replies"][0]["error"].is_string(), "{full}");
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn overlapping_retries_share_one_place_and_a_mixed_group_can_take_the_last_place() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut first = handshake(&lever.person);
    let mut second = handshake(&lever.person);
    let request = limited_task(&parent, "same", "wait");
    write_frame(&mut first, &request).unwrap();
    write_frame(&mut second, &request).unwrap();
    let accepted = read_until(&mut first, |v| v.get("reply").is_some());
    assert_eq!(accepted["reply"], "delegated", "{accepted}");
    assert_eq!(read_until(&mut second, |v| v.get("reply").is_some()), accepted);
    assert_eq!(
        call(&mut first, limited_task(&parent, "another", "wait"))["reply"],
        "delegated"
    );

    let mut mixed = give("last", &["Withheld", "wait"]);
    mixed["arguments"]["assignments"][0]["model"] = json!("unavailable");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([mixed, mixed]));
    let results = tool_results(&mut peer, &parent, n);
    let receipt = &results["replies"][0];
    assert_eq!(&results["replies"][1], receipt);
    assert!(receipt["tasks"][0]["refusal"].is_string(), "{results}");
    assert!(receipt["tasks"][1]["child"].is_string(), "{results}");
    let tasks = call(&mut first, json!({"op":"tasks","thread":parent}));
    let tasks = tasks["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 4);
    assert_eq!(tasks.iter().filter(|task| task["state"] == "working").count(), 3);
    assert_eq!(
        call(&mut first, limited_task(&parent, "excess", "wait"))["code"],
        "refused"
    );
    assert_eq!(call(&mut first, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn delegation_settings_stay_on_the_person_socket_when_a_harness_is_disabled() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fixture"]}});
    assert_eq!(call(&mut peer, settings)["reply"], "ok");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([give("disabled", &["Check"])]));
    let refused = tool_results(&mut peer, &parent, n);
    assert_eq!(refused["replies"], json!([{"error":NO_HARNESS}]));
    let denied = call(&mut peer, limited_task(&parent, "direct", "Check"));
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(
        denied["message"],
        "Assignment 1 (fixture): delegation is off for this harness"
    );
    assert_eq!(
        store(&lever)
            .query_row("SELECT COUNT(*) FROM task_groups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(!dir.0.join("review-opened").exists());
}

#[test]
fn a_project_exclusion_refuses_only_the_harness_it_leaves_out() {
    let dir = TempDir::new();
    let other = dir.0.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(dir.0.join("full"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("other", "Other", &other)]);
    let mut peer = handshake(&lever.person);
    let (parent, n) = send(&mut peer, None, "Ready");
    turn_events(&mut peer, &parent, n);
    call(&mut peer, json!({"op":"instances"}));
    for id in ["fixture", "other"] {
        call(&mut peer, json!({"op":"models","instance":id,"cwd":"/tmp"}));
    }
    let rules = call(
        &mut peer,
        json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":"/tmp","allowed":["fixture"]}]}),
    );
    assert_eq!(rules["reply"], "ok", "{rules}");
    let left_out = "this project does not allow delegation to this harness";
    let mut direct = limited_task(&parent, "withheld", "Withheld");
    direct["assignments"][0]["instance"] = json!("other");
    let denied = call(&mut peer, direct);
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(denied["message"], format!("Assignment 1 (other): {left_out}"));
    let mut alone = give("alone", &["Withheld"]);
    alone["arguments"]["assignments"][0]["instance"] = json!("other");
    let mut pair = give("check", &["Allowed", "Withheld"]);
    pair["arguments"]["assignments"][1]["instance"] = json!("other");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([alone, pair]));
    let results = tool_results(&mut peer, &parent, n);
    assert_eq!(results["replies"][0], json!({"error":NO_HARNESS}));
    let receipt = &results["replies"][1];
    assert!(receipt["tasks"][0]["child"].is_string(), "{results}");
    assert_eq!(receipt["tasks"][1]["refusal"], left_out, "{results}");
    task_ended(&mut peer, &receipt["tasks"][0]);
    assert_eq!(
        store(&lever)
            .query_row("SELECT COUNT(*) FROM task_groups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(dir.0.join("review-opened").exists());
    assert!(!other.join("review-opened").exists());
}

#[test]
fn task_purposes_survive_live_updates_history_retries_and_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let mut request = give("purpose", &["Private review", "Withheld"]);
    let args = &mut request["arguments"];
    args["purpose"] = json!("Reviewing the change");
    args["assignments"][0]["purpose"] = json!("Checking recovery");
    args["assignments"][1]["purpose"] = json!("Checking access");
    args["assignments"][1]["model"] = json!("missing");
    let mut renamed = request.clone();
    renamed["arguments"]["purpose"] = json!("Other group");
    let mut changed = request.clone();
    changed["arguments"]["assignments"][0]["purpose"] = json!("Other task");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request, request, renamed, changed]));
    let replies = tool_results(&mut peer, &parent, n);
    let receipt = &replies["replies"][0];
    assert_eq!(receipt["reply"], "delegated", "{replies}");
    assert_eq!(receipt, &replies["replies"][1]);
    for index in [2, 3] {
        assert!(replies["replies"][index]["error"].is_string());
    }
    let done = task_ended(&mut watcher, &receipt["tasks"][0]);
    assert_eq!(done["purpose"], "Checking recovery");
    assert_eq!(done["group_purpose"], "Reviewing the change");
    assert!(!done.to_string().contains("Private review"));
    assert_eq!(report(&mut peer, &parent, n)[0]["answer"], "Independent answer");
    let query = json!({"op":"tasks","thread":parent});
    let before = call(&mut peer, query.clone());
    assert_eq!(before["tasks"][0], done);
    assert_eq!(before["tasks"][1]["purpose"], "Checking access");
    assert_eq!(before["tasks"][1]["group_purpose"], "Reviewing the change");
    assert!(!before.to_string().contains("Withheld"));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    assert_eq!(call(&mut peer, query), before);
    assert_eq!(
        resume(&mut peer, &parent)["turns"][n as usize - 1]["tasks"],
        before["tasks"]
    );
}

#[test]
fn misleading_or_excessive_task_labels_are_refused_before_launch() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut calls = Vec::new();
    for label in ["   ", "Line\nbreak", "Left\u{202e}right", &"x".repeat(97)] {
        for group in [true, false] {
            let mut submit = give("label", &["Private review"]);
            let args = &mut submit["arguments"];
            if group {
                args["purpose"] = json!(label);
            } else {
                args["assignments"][0]["purpose"] = json!(label);
            }
            calls.push(submit);
        }
    }
    let n = send_calls(&dir.0, &mut peer, &parent, json!(calls));
    let replies = tool_results(&mut peer, &parent, n);
    assert_eq!(replies["replies"].as_array().unwrap().len(), calls.len());
    for item in replies["replies"].as_array().unwrap() {
        assert!(item["error"].is_string(), "{replies}");
    }
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
    assert!(tasks["tasks"].as_array().unwrap().is_empty());
    assert!(!dir.0.join("review-opened").exists());
}

#[test]
fn the_council_uses_the_chosen_reviewers_and_cites_one_report_even_if_one_is_stopped() {
    for (cancel, limited) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = TempDir::new();
        let choices = ["first", "middle", "last"];
        let mut instances = Vec::new();
        std::fs::write(dir.0.join("full"), "").unwrap();
        for (name, finding) in choices.into_iter().zip(["Allow three", "Keep two", "Allow three"]) {
            let home = dir.0.join(name);
            std::fs::create_dir(&home).unwrap();
            std::fs::write(home.join("workspace"), name).unwrap();
            let answer = if cancel && name == "middle" { "" } else { finding };
            std::fs::write(home.join("finding"), answer).unwrap();
            if !limited {
                std::fs::write(home.join("full"), "").unwrap();
            }
            instances.push(codex_instance(name, name, &home));
        }
        let lever = start_with_instances(&dir.0, instances);
        let mut peer = handshake(&lever.person);
        let (parent, first) = send(&mut peer, None, "Prepare the review");
        turn_events(&mut peer, &parent, first);
        call(&mut peer, json!({"op":"instances"}));
        for name in choices {
            call(&mut peer, json!({"op":"models","instance":name,"cwd":"/tmp"}));
        }
        let brief = "Independently review e6161eb..68785d8. Check limits.py line 2.";
        let mut request = give("council", &[brief; 3])["arguments"].clone();
        request["purpose"] = json!("Reviewing the change");
        for (i, name) in choices.iter().enumerate() {
            let assignment = &mut request["assignments"][i];
            assignment["instance"] = json!(name);
            if !limited {
                assignment.as_object_mut().unwrap().remove("access");
            }
        }
        let run = |peer: &mut UnixStream, request: &Value| {
            std::fs::write(dir.0.join("council"), request.to_string()).unwrap();
            let (_, turn) = send(peer, Some(&parent), "Run the council");
            (turn, text_of(&turn_events(peer, &parent, turn)))
        };
        for field in ["instance", "model", "effort"] {
            let mut missing = request.clone();
            missing["assignments"][1][field] = json!("absent");
            let who = if field == "instance" { "absent" } else { "middle" };
            assert_eq!(run(&mut peer, &missing).1, format!("{who} is unavailable"));
        }
        let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
        assert_eq!(tasks["tasks"], json!([]));

        let (mut n, answer) = run(&mut peer, &request);
        let receipt: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let tasks = receipt["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(receipt["turn"], n);
        let access = if limited { "commands" } else { "parent" };
        assert!(tasks.iter().all(|task| task["access"] == access), "{receipt}");
        let heard = if limited { "reviews" } else { "briefs" };
        if cancel {
            crate::common::wait_until("the second review", || dir.0.join("middle").join(heard).is_file());
            let stop = json!({"name":"cancel_task","arguments":{"task":tasks[1]["task"]}});
            n = send_calls(&dir.0, &mut peer, &parent, json!([stop]));
            assert_eq!(tool_results(&mut peer, &parent, n)["replies"][0]["reply"], "ok");
        }
        let events = turn_events(&mut peer, &parent, n + 1);
        let cite = |i: usize| format!("{} turn 1", tasks[i]["child"].as_str().unwrap());
        let dissent = if cancel { "stopped" } else { "Keep two" };
        assert_eq!(
            text_of(&events),
            format!("Allow three ({}, {})\n{dissent} ({})", cite(0), cite(2), cite(1))
        );
        expect_delivery(&store(&lever), "delivered");
        for (i, name) in choices.iter().enumerate() {
            let message = std::fs::read_to_string(dir.0.join(name).join(heard)).unwrap();
            assert_eq!(message, format!("{brief}\n"));
            let sandbox = std::fs::read_to_string(dir.0.join(name).join("access")).unwrap();
            assert_eq!(sandbox == "dangerFullAccess/never", !limited, "{sandbox}");
            let read = json!({"name":"task_result","arguments":{"task":tasks[i]["task"]}});
            let turn = send_calls(&dir.0, &mut peer, &parent, json!([read]));
            let result = tool_results(&mut peer, &parent, turn);
            let limited_task = &result["replies"][0];
            assert_eq!(limited_task["instance"], *name);
            assert_eq!(limited_task["child"]["thread"], tasks[i]["child"]);
            assert_eq!(limited_task["child"]["turn"], 1);
            assert!(!result.to_string().contains(brief));
            if cancel && i == 1 {
                assert_eq!(limited_task["state"], "stopped");
                assert!(limited_task["answer"].is_null());
            } else {
                assert_eq!(limited_task["answer"], if i == 1 { "Keep two" } else { "Allow three" });
            }
        }
        let record = resume(&mut peer, &parent);
        let turns = record["turns"].as_array().unwrap();
        assert_eq!(turns.iter().filter(|t| t["origin"] == "task-result").count(), 1);
        assert!(!record.to_string().contains(brief));
    }
}

#[test]
fn a_late_delegation_approval_cannot_revive_a_stopped_group_with_the_same_key() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut person = handshake(&lever.person);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(call(&mut person, settings)["reply"], "ok");
    let pending = bridge_assignment("inspect", "Withheld brief");
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([pending]));
    let ask = read_until(&mut peer, |event| event["event"] == "request");
    assert_eq!(ask["state"], "waiting");
    let mut assignment = bridge_assignment("inspect", "Withheld brief")["arguments"].clone();
    for (field, value) in [
        ("op", json!("delegate")),
        ("thread", json!(parent)),
        ("turn", json!(turn)),
    ] {
        assignment[field] = value;
    }
    let hold = dir.0.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let receipt = call(&mut person, assignment);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    crate::common::wait_until("checking access", || dir.0.join("checking-review").exists());
    let stop = json!({"op":"stop-group","thread":parent,"group":receipt["group"]});
    assert_eq!(call(&mut person, stop)["reply"], "ok");
    std::fs::remove_file(hold).unwrap();
    let yes = json!({"op":"answer","thread":parent,"request":ask["request"],"answer":"once"});
    assert_eq!(call(&mut person, yes)["reply"], "ok");
    let result = tool_results(&mut peer, &parent, turn);
    assert_eq!(result["replies"][0], receipt);
    let tasks = call(&mut person, json!({"op":"tasks","thread":parent}));
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(tasks["tasks"][0]["state"], "stopped");
    assert_eq!(tasks["tasks"][0]["group_stopped"], true);
    expect_delivery(&store(&lever), "suppressed");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn group_stop_while_checking_access_survives_a_late_confirmation_retry_and_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let hold = dir.0.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let request = limited_task(&parent, "one", "Withheld brief");
    let receipt = call(&mut peer, request.clone());
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    crate::common::wait_until("checking the review", || dir.0.join("checking-review").exists());
    let sibling = call(&mut peer, limited_task(&parent, "two", "Private review"));
    assert_eq!(sibling["reply"], "delegated", "{sibling}");
    let stop = json!({"op":"stop-group","thread":parent,"group":receipt["group"]});
    assert_eq!(call(&mut peer, stop.clone())["reply"], "ok");
    std::fs::remove_file(hold).unwrap();
    drop(peer);
    let mut peer = handshake(&lever.person);
    assert_eq!(call(&mut peer, request.clone()), receipt);
    let stopped = task_ended(&mut drawer, &receipt);
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["group_stopped"], true);
    assert!(stopped.get("progress_turn").is_none() && stopped.get("prompt_may_have_been_sent").is_none());
    let report = report(&mut drawer, &parent, 1);
    assert_eq!(report.len(), 1);
    assert_eq!(report[0]["id"], sibling["tasks"][0]["task"]);
    assert!(report[0].get("return_pending").is_none());
    assert_eq!(report[0]["answer"], "Independent answer");
    let tasks = json!({"op":"tasks","thread":parent});
    let saved = call(&mut peer, tasks.clone());
    assert_eq!(saved["tasks"][0]["state"], "done");
    assert_eq!(saved["tasks"][1], stopped);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    assert_eq!(call(&mut peer, request), receipt);
    assert_eq!(call(&mut peer, tasks.clone()), saved);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len(), 2);
    assert_eq!(record["turns"][0]["tasks"][0], stopped);
    assert_eq!(record["turns"][1]["origin"], "task-result");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    call(&mut peer, json!({"op":"instances"}));
    let follow = call(&mut peer, json!({"op":"send","thread":child,"text":"Another question"}));
    assert_eq!(follow["reply"], "sent", "{follow}");
    let events = turn_events(&mut peer, child, 2);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(call(&mut peer, tasks), saved);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\nAnother question\n"
    );
}

#[test]
fn a_live_parent_can_stop_one_group_without_losing_a_finding_or_controlling_a_promoted_child() {
    for briefs in [&["part 1", "part 2"][..], &["part 1", "part 2", "wait"]] {
        stop_after_promotion(briefs);
    }
}

fn stop_after_promotion(briefs: &[&str]) {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &parent);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, briefs);
    let tasks = &receipt["tasks"];
    crate::common::wait_until("all assignments", || {
        dir.0.join("ready-1").exists()
            && dir.0.join("ready-2").exists()
            && std::fs::read_to_string(dir.0.join("reviews")).is_ok_and(|text| text.lines().count() == briefs.len())
    });
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let mut first = task_ended(&mut watcher, &tasks[0]);
    assert_eq!(first["state"], "done");
    let promote = json!({"op":"promote","thread":tasks[1]["child"],"task":tasks[1]["task"]});
    assert_eq!(call(&mut peer, promote)["reply"], "ok");
    let promoted = read_until(&mut watcher, |event| {
        event["event"] == "task" && event["task"]["id"] == tasks[1]["task"] && event["task"]["independent"] == true
    });
    assert_eq!(promoted["task"]["return_pending"], true);
    let other = call(&mut peer, limited_task(&parent, "other", "part 3"));
    assert_eq!(other["reply"], "delegated", "{other}");
    crate::common::wait_until("sibling assignment", || dir.0.join("ready-3").exists());
    let stop = json!({"name":"cancel_task","arguments":{"group":receipt["group"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([stop, stop]));
    let replies = tool_results(&mut peer, &parent, n);
    for reply in replies["replies"].as_array().unwrap() {
        assert_eq!(reply["reply"], "ok", "{replies}");
    }
    let stopped = tasks.get(2).map(|task| {
        let stopped = task_ended(&mut watcher, task);
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["group_stopped"], true);
        stopped
    });
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    let independent = task_ended(&mut watcher, &tasks[1]);
    assert_eq!(independent["independent"], true);
    assert_eq!(independent["state"], "done");
    assert_eq!(independent["group_stopped"], true);
    assert!(independent.get("return_pending").is_none());
    std::fs::write(dir.0.join("release-3"), "").unwrap();
    let report = report(&mut peer, &parent, n);
    assert_eq!(report.len(), 1);
    assert_eq!(report[0]["id"], other["tasks"][0]["task"]);
    let saved = call(&mut peer, json!({"op":"tasks","thread":parent}));
    first["group_stopped"] = json!(true);
    assert_eq!(saved["tasks"][1], first);
    assert_eq!(saved["tasks"][2], independent);
    assert_eq!(saved["tasks"].get(3), stopped.as_ref());
    let read = json!({"name":"task_result","arguments":{"task":tasks[0]["task"]}});
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([read]));
    let result = tool_results(&mut peer, &parent, turn);
    assert_eq!(result["replies"][0]["answer"], "Finding 1");
    assert_eq!(result["replies"][0]["group_stopped"], true);
    let record = resume(&mut peer, &parent);
    assert_eq!(
        record["turns"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["origin"] == "task-result")
            .count(),
        1
    );
}

#[test]
fn promotion_during_a_group_keeps_the_first_result_and_only_spares_the_new_branch() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let (n, receipt) = group(&mut peer, &dir.0, &parent, &["part 1", "part 2", "wait"]);
    let tasks = &receipt["tasks"];
    let db = store(&lever);
    crate::common::wait_until("three reviews", || {
        dir.0.join("ready-1").exists()
            && dir.0.join("ready-2").exists()
            && std::fs::read_to_string(dir.0.join("reviews")).is_ok_and(|text| text.lines().count() == 3)
    });
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let first = task_ended(&mut peer, &tasks[0]);
    let mut person = handshake(&lever.person);
    let promoted = call(
        &mut person,
        json!({"op":"promote","thread":tasks[1]["child"],"task":tasks[1]["task"]}),
    );
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
    assert_eq!(task_ended(&mut peer, &tasks[2])["state"], "stopped");
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    let independent = task_ended(&mut peer, &tasks[1]);
    assert_eq!(independent["state"], "done");
    assert_eq!(independent["independent"], true);
    expect_delivery(&db, "suppressed");
    let record = resume(&mut person, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len() as u64, n);
    let saved = &record["turns"][n as usize - 1]["tasks"];
    assert_eq!(saved[0], first);
    assert_eq!(saved[1], independent);
    assert_eq!(saved[2]["state"], "stopped");
    assert_eq!(
        resume(&mut person, tasks[0]["child"].as_str().unwrap())["turns"][0]["answer"],
        "Finding 1"
    );
}
