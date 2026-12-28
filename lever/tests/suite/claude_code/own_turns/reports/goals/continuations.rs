mod ordering;

use super::*;

fn release(dir: &Path, name: &str) {
    std::fs::write(dir.join(name), "").unwrap();
}

fn announced(book: &mut Conversation, dir: &Path, gate: &str) {
    let page = book.page();
    assert_eq!(page["goals"][0]["scope"]["background"], 1, "{page}");
    release(dir, gate);
    common::wait_until("the command to finish before its report begins", || {
        book.page()["goals"][0].get("scope").is_none()
    });
}

fn started(id: &str) -> Value {
    json!({"step":"emit","message":{"type":"user","message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":format!("start-{id}"),"content":"Running","is_error":false}]}}})
}

fn stop_requests(dir: &Path) -> Vec<Value> {
    live_log_entries(&dir.join("log"))
        .into_iter()
        .filter(|event| event["event"] == "stop_task")
        .map(|event| event["task_id"].clone())
        .collect()
}

fn late(book: &mut Conversation, turn: u64) {
    assert_eq!(own_turn(&mut book.peer), turn);
    let events = turn_events(&mut book.peer, &book.thread, turn);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    assert_eq!(text_of(&events), "");
}

#[test]
fn goal_continuation_a_prompt_waits_for_the_announced_report_before_init() {
    let dir = TempDir::new();
    let mut draft = command("draft", json!([targets("report"),{"step":"text","text":"Reviewed."}]));
    draft["before_submit"] = json!(dir.0.join("submit"));
    let mut book = Conversation::with_launch(&dir.0, json!([{"step":"text","text":"Compared."}]), draft);
    announced(&mut book, &dir.0, "ready");
    let saved = book.submit(1, "Compare endings");
    assert_eq!(saved["reply"], "queued", "{saved}");
    assert_eq!(book.page()["goals"][1]["scope"]["queued"], 1);
    release(&dir.0, "submit");
    assert_eq!(own_turn(&mut book.peer), 3);
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 3)), "Reviewed.");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 4)), "Compared.");
    assert_eq!(json!(calls(&dir.0)), json!([["report", false]]));
}

#[test]
fn goal_continuation_a_command_started_in_a_report_obeys_the_original_stop() {
    let dir = TempDir::new();
    let mut nested = command(
        "nested",
        json!([{"step":"sleep_ms","ms":500},{"step":"text","text":"Old work."}]),
    );
    nested["until"] = json!(dir.0.join("finish"));
    nested["before_submit"] = json!(dir.0.join("submit"));
    let report = json!([nested,started("nested"),{"step":"text","text":"Checking."}]);
    let mut book = Conversation::start(&dir.0, json!([{"step":"text","text":"Compared."}]), report);
    release(&dir.0, "ready");
    assert_eq!(own_turn(&mut book.peer), 3);
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 3)), "Checking.");
    book.send(1, "Compare endings");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 4)), "Compared.");
    announced(&mut book, &dir.0, "finish");
    book.change(0, "stop", 1);
    book.change(0, "resume", 2);
    release(&dir.0, "submit");
    late(&mut book, 5);
    assert!(stop_requests(&dir.0).is_empty());
}

#[test]
fn goal_continuation_an_idle_helpers_late_report_stays_stopped() {
    let dir = TempDir::new();
    let mut draft = command(
        "draft",
        json!([{"step":"sleep_ms","ms":500},{"step":"text","text":"Old work."}]),
    );
    draft["agent"] = json!(true);
    let mut book = Conversation::with_launch(&dir.0, json!([{"step":"text","text":"Compared."}]), draft);
    book.send(1, "Compare endings");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 3)), "Compared.");
    book.change(0, "stop", 1);
    common::wait_until("Stop to reach the helper", || !stop_requests(&dir.0).is_empty());
    release(&dir.0, "ready");
    late(&mut book, 4);
    assert_eq!(stop_requests(&dir.0), ["draft"]);
    let log = live_log_entries(&dir.0.join("log"));
    assert_eq!(
        log.iter().filter(|event| event["event"] == "interrupt").count(),
        1,
        "{log:?}"
    );
}

#[test]
fn goal_continuation_stopping_an_idle_helper_spares_another_goals_announced_report() {
    for gate in ["before_init", "before_submit"] {
        stopped_helper_beside_report(gate);
    }
}

fn stopped_helper_beside_report(gate: &str) {
    let dir = TempDir::new();
    let mut draft = command("draft", json!([targets("read"),{"step":"text","text":"Reviewed."}]));
    draft[gate] = json!(dir.0.join("submit"));
    let mut helper = command("helper", json!([]));
    helper["agent"] = json!(true);
    helper["until"] = json!(dir.0.join("finish"));
    let next = json!([helper,started("helper"),{"step":"text","text":"Comparing."}]);
    let mut book = Conversation::configured(
        &dir.0,
        next,
        draft,
        &[
            "--stop-timeout-ms".into(),
            "150".into(),
            "--wake-quiet-ms".into(),
            "5000".into(),
        ],
    );
    book.send(1, "Compare endings");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 3)), "Comparing.");
    announced(&mut book, &dir.0, "ready");
    if gate == "before_init" {
        ordering::logged(&dir.0, "report_submitted");
    }
    book.change(1, "stop", 1);
    common::wait_until("Stop to reach the helper", || !stop_requests(&dir.0).is_empty());
    std::thread::sleep(std::time::Duration::from_millis(350));
    release(&dir.0, "submit");
    assert_eq!(own_turn(&mut book.peer), 4);
    let events = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "Reviewed.");
    assert_eq!(json!(calls(&dir.0)), json!([["read", false]]));
    assert_eq!(stop_requests(&dir.0), ["helper"]);
    assert!(
        !live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|event| event["event"] == "interrupt")
    );
}

#[test]
fn goal_continuation_stop_reaches_only_the_new_command_before_its_tool_result() {
    let dir = TempDir::new();
    let next = json!([command("other",json!([])),{"step":"text","text":"Comparing."},{"step":"sleep_ms","ms":30000}]);
    let mut book = Conversation::start(&dir.0, next, json!([{"step":"text","text":"Reviewed."}]));
    book.send(1, "Compare endings");
    read_until(&mut book.peer, |event| event["event"] == "text" && event["turn"] == 3);
    let page = book.page();
    book.change(1, "stop", 1);
    let ending = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(ending.last().unwrap()["event"], "stopped", "{ending:?}");
    ordering::logged(&dir.0, "stop_task");
    assert_eq!(stop_requests(&dir.0), ["other"]);
    assert_eq!(page["goals"][1]["scope"]["background"], 1, "{page}");
    assert_eq!(book.page()["goals"][0]["scope"]["background"], 1);
}

#[test]
fn goal_arrival_a_completion_without_a_report_releases_the_waiting_message() {
    let dir = TempDir::new();
    let mut draft = command("draft", json!([]));
    draft["notification_only"] = json!(true);
    let mut book = Conversation::configured(
        &dir.0,
        json!([{"step":"text","text":"Compared."}]),
        draft,
        &["--wake-quiet-ms".into(), "500".into()],
    );
    announced(&mut book, &dir.0, "ready");
    let saved = book.submit(1, "Compare endings");
    assert!(matches!(saved["reply"].as_str(), Some("queued" | "sent")), "{saved}");
    book.peer
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let events = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(text_of(&events), "Compared.");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(book.page()["goals"][1].get("scope").is_none());
}

fn delayed(dir: &Path, steps: Value) -> Conversation {
    overlapping(
        dir,
        command("draft", steps),
        json!([{"step":"text","text":"Compared."}]),
        json!({}),
    )
}

fn overlapping(dir: &Path, mut draft: Value, next: Value, options: Value) -> Conversation {
    draft["before_submit"] = json!(dir.join("submit"));
    let mut book = Conversation::scripted(dir, next, draft, &["--wake-quiet-ms".into(), "500".into()], options);
    announced(&mut book, dir, "ready");
    let saved = book.submit(1, "Compare endings");
    assert!(matches!(saved["reply"].as_str(), Some("queued" | "sent")), "{saved}");
    common::wait_within(std::time::Duration::from_secs(5), "the unacknowledged message", || {
        live_log_entries(&dir.join("log"))
            .iter()
            .any(|event| event["event"] == "steer_queued")
    });
    book
}

#[test]
fn goal_delayed_report_stays_stopped_after_the_new_prompt_reaches_claude() {
    let dir = TempDir::new();
    let mut book = delayed(
        &dir.0,
        json!([{"step":"sleep_ms","ms":500},{"step":"text","text":"Old work."}]),
    );
    book.change(0, "stop", 1);
    release(&dir.0, "submit");
    late(&mut book, 4);
    let events = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(text_of(&events), "Compared.");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
}

fn stop_waiting_prompt(before_submit: bool) {
    let dir = TempDir::new();
    let mut book = delayed(
        &dir.0,
        json!([
            {"step":"command","id":"review","movable":false,"until":dir.0.join("finish")},
            {"step":"text","text":"Reviewed."}
        ]),
    );
    if !before_submit {
        release(&dir.0, "submit");
        common::wait_within(std::time::Duration::from_secs(5), "the first goal's report", || {
            book.page()["goals"][0]["scope"]["turn"] == 4
        });
    }
    book.change(1, "stop", 1);
    common::wait_within(std::time::Duration::from_secs(5), "Stop to reach Claude Code", || {
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|event| matches!(event["event"].as_str(), Some("interrupt" | "cancel_async_message")))
    });
    let log = live_log_entries(&dir.0.join("log"));
    let waiting = log.iter().find(|event| event["event"] == "steer_queued").unwrap();
    assert!(
        log.iter().any(|event| event["event"] == "cancel_async_message"
            && event["message_uuid"] == waiting["uuid"]
            && event["cancelled"] == true),
        "{log:?}"
    );
    assert!(!log.iter().any(|event| event["event"] == "interrupt"), "{log:?}");
    if before_submit {
        release(&dir.0, "submit");
    }
    release(&dir.0, "finish");
    assert_eq!(own_turn(&mut book.peer), 4);
    let report = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(text_of(&report), "Reviewed.");
    assert_eq!(report.last().unwrap()["event"], "done", "{report:?}");
    let history = call(&mut book.person, json!({"op":"resume","thread":book.thread}));
    assert_eq!(history["turns"][2]["state"], "stopped", "{history}");
    assert_eq!(history["turns"][2]["answer"], "", "{history}");
    assert_eq!(history["turns"].as_array().unwrap().len(), 4);
}

#[test]
fn goal_pending_prompt_stop_withdraws_only_the_new_prompt_before_the_report_begins() {
    stop_waiting_prompt(true);
}

#[test]
fn goal_pending_prompt_stop_withdraws_only_the_new_prompt_during_the_report() {
    stop_waiting_prompt(false);
}
