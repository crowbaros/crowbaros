use super::*;

const LOST: &str =
    "stream disconnected before completion: Transport error: network error: error decoding response body";
const REFUSED: &str =
    "unexpected status 401 Unauthorized: Incorrect API key provided., url: http://127.0.0.1:1/v1/responses";

fn retry(peer: &mut UnixStream, thread: &str, turn: u64) -> Value {
    call(
        peer,
        json!({"op":"send","thread":thread,"text":"","retry":{"turn":turn}}),
    )
}

#[test]
fn a_codex_turn_that_waits_for_the_network_ends_and_says_so() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "no network");
    let events = turn_events(&mut peer, &thread, turn);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert_eq!(
        failed["failure"],
        json!({"cause":"unreachable","instance":"fixture","harness":"Fixture"})
    );
    assert_eq!(failed["retry"], json!({}));
    let again = retry(&mut peer, &thread, turn);
    assert_eq!(
        (&again["reply"], &again["turn"]),
        (&json!("sent"), &json!(2)),
        "{again}"
    );
    assert_eq!(resume(&mut peer, &thread)["turns"][1]["message"], "no network");
}

#[test]
fn codex_keeps_the_half_it_said_when_the_network_goes_and_goes_on_when_it_returns() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "network returns");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let (thread, turn) = send(&mut peer, None, "network lost");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["failure"]["cause"], "unreachable", "{events:?}");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["answer"], "Half an answer");
    let refused = retry(&mut peer, &thread, turn);
    assert_eq!(refused["code"], "may-repeat", "{refused}");
}

#[test]
fn what_a_command_prints_is_not_the_model_answering_and_an_answer_after_the_end_clears_the_cause() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "noisy command");
    let events = turn_events(&mut peer, &thread, turn);
    let failed = events.last().unwrap();
    assert_eq!(failed["failure"]["cause"], "unreachable", "{events:?}");
    let ask = failed["retry"]["ask"].as_str().unwrap();
    assert!(ask.contains("“serve”"), "{ask}");
    let (thread, turn) = send(&mut peer, None, "late answer");
    let events = turn_events(&mut peer, &thread, turn);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert!(failed.get("failure").is_none(), "{failed}");
    assert_eq!(
        failed["message"],
        "Lever ended this turn after Codex waited too long for the network."
    );
}

fn helped(steps: &[&str]) -> (TempDir, RunningLever, UnixStream, String) {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let mut thread = None;
    for step in steps {
        let (id, turn) = send(&mut peer, thread.as_deref(), &format!("network: {step}"));
        turn_events(&mut peer, &id, turn);
        thread = Some(id);
    }
    (dir, lever, peer, thread.unwrap())
}

fn helper_ends(peer: &mut UnixStream, thread: &str) -> Value {
    let mut helper = Value::Null;
    crate::common::wait_until("the helper to end", || {
        helper = resume(peer, thread)["turns"][0]["subagents"][0].clone();
        helper["state"] != "working"
    });
    helper
}

fn interrupts(dir: &TempDir) -> String {
    std::fs::read_to_string(dir.0.join("interrupts")).unwrap_or_default()
}

#[test]
fn a_helper_without_a_network_ends_alone_while_its_parent_answers() {
    let (dir, _lever, mut peer, thread) =
        helped(&["helper starts, helper offline, parent offline, helper offline, parent says, parent ends"]);
    let helper = helper_ends(&mut peer, &thread);
    assert_eq!(helper["state"], "failed", "{helper}");
    assert_eq!(
        helper["error"],
        "Codex could not reach its Model and was still waiting for the network."
    );
    let turn = resume(&mut peer, &thread)["turns"][0].clone();
    assert_eq!(
        (&turn["state"], &turn["answer"]),
        (&json!("done"), &json!("Still here. ")),
        "{turn}"
    );
    assert_eq!(interrupts(&dir), "helper\n");
}

#[test]
fn a_helper_that_outlives_its_parent_and_loses_the_network_leaves_the_next_turn_alone() {
    let (_dir, _lever, mut peer, thread) =
        helped(&["helper starts, parent ends, helper offline, helper offline, helper offline"]);
    assert_eq!(helper_ends(&mut peer, &thread)["state"], "failed");
    let (_, turn) = send(&mut peer, Some(&thread), "no network");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["failure"]["cause"], "unreachable", "{events:?}");
}

#[test]
fn a_helper_that_lost_the_network_stays_failed_when_its_parent_waits_for_it_or_closes_it() {
    let (_dir, _lever, mut peer, thread) = helped(&["helper starts, parent ends, helper offline, helper offline"]);
    let failed = helper_ends(&mut peer, &thread);
    assert_eq!(failed["state"], "failed", "{failed}");
    let text = "network: helper closed, helper waited, parent offline, parent offline";
    let (_, turn) = send(&mut peer, Some(&thread), text);
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["failure"]["cause"], "unreachable", "{events:?}");
    assert_eq!(resume(&mut peer, &thread)["turns"][0]["subagents"][0], failed);
    let again = json!({"op":"send","thread":thread,"text":"","retry":{"turn":turn,"repeat":true}});
    let again = call(&mut peer, again);
    assert_eq!(again["turn"], turn + 1, "{again}");
}

#[test]
fn goal_shutdown_an_earlier_wake_never_cancels_the_next_helper_turn_in_the_same_read() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    std::fs::create_dir(&book).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let first = call(
        &mut peer,
        json!({"op":"send","project":project,"conversation":project,"cwd":book,"instance":"fixture","mode":"unrestricted","text":"Plan this book","draft_key":"first"}),
    );
    let thread = first["thread"].as_str().unwrap();
    turn_events(&mut peer, thread, 1);
    let change = |peer: &mut UnixStream, key: u64, request: Value| {
        let result = call(
            peer,
            json!({"op":"change-goal","project":project,"thread":thread,"version":1,"key":format!("{key:032x}"),"change":request}),
        );
        assert_eq!(result["reply"], "goal-changed", "{result}");
        result["goal"]["goal"].clone()
    };
    let a = change(&mut peer, 1, json!({"kind":"add","turn":1,"text":"Review the index"}));
    let b = change(&mut peer, 2, json!({"kind":"add","turn":1,"text":"Check names"}));
    let ask = |peer: &mut UnixStream, goal: &Value, turn: u64, text: &str| {
        let r = call(
            peer,
            json!({"op":"send","thread":thread,"conversation":project,"draft_key":format!("draft-{turn}"),"expected_mode":"unrestricted",
            "workspace":{"type":"root","folder":book},"text":text,"goal":{"goal":goal,"expected_revision":1}}),
        );
        assert_eq!(r["turn"], turn, "{r}");
        turn_events(peer, thread, turn);
    };
    ask(&mut peer, &a, 2, "network: helper starts, helper ends, parent ends");
    change(&mut peer, 3, json!({"kind":"stop","goal":a,"expected_revision":1}));
    ask(&mut peer, &b, 3, "network: helper changes, parent ends");
    ask(&mut peer, &b, 4, "network: helper ends, parent ends");
    let turns = resume(&mut peer, thread)["turns"].clone();
    let interrupted = std::fs::read_to_string(dir.0.join("interrupted-helpers")).unwrap_or_default();
    assert!(!interrupted.lines().any(|id| id == "fresh"), "{interrupted}: {turns}");
    assert_eq!(turns[2]["subagents"][0]["state"], "done", "{turns}");
}

#[test]
fn goal_shutdown_a_codex_input_stopped_before_the_worker_wakes_stays_stopped() {
    let (dir, _lever, mut peer, thread) = helped(&["helper starts, helper ends, parent ends"]);
    let (_, sent) = send(&mut peer, Some(&thread), "network: parent follows, parent says");
    read_until(&mut peer, |v| v["event"] == "text" && v["turn"] == sent);
    write_frame(&mut peer, &json!({"op":"stop","thread":thread,"turn":sent})).unwrap();
    assert_eq!(
        turn_events(&mut peer, &thread, sent).last().unwrap()["event"],
        "stopped"
    );
    let (_, next) = send(&mut peer, Some(&thread), "network: helper continues, parent ends");
    turn_events(&mut peer, &thread, next);
    let (_, last) = send(&mut peer, Some(&thread), "network: parent ends");
    turn_events(&mut peer, &thread, last);
    let turns = &resume(&mut peer, &thread)["turns"];
    assert_eq!(turns[0]["subagents"][0]["state"], "done", "{turns}");
    assert_eq!(turns[1]["subagents"][0]["state"], "stopped", "{turns}");
    assert_eq!(turns[2]["state"], "done", "{turns}");
    assert_eq!(interrupts(&dir), "parent\nhelper\n");
}

#[test]
fn goal_shutdown_two_codex_runs_in_one_read_keep_their_own_launch_turns() {
    let (_dir, _lever, mut peer, thread) = helped(&[
        "helper starts, helper ends, parent ends",
        "parent follows, parent ends",
        "helper changes, parent ends",
        "helper ends, parent ends",
    ]);
    let rec = resume(&mut peer, &thread);
    for index in 0..3 {
        assert_eq!(rec["turns"][index]["subagents"][0]["state"], "done", "{rec}");
    }
    assert!(rec["turns"][3]["subagents"][0].is_null(), "{rec}");
}

#[test]
fn goal_shutdown_codex_can_report_a_whole_run_before_the_input_is_named() {
    for restart in [false, true] {
        let (dir, mut lever, mut peer, thread) = helped(&["helper starts, helper ends, parent ends"]);
        if restart {
            lever.kill_and_wait();
            lever = start(&dir.0);
            peer = handshake(&lever.person);
            call(&mut peer, json!({"op":"instances"}));
            call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        }
        let (_, turn) = send(
            &mut peer,
            Some(&thread),
            "network: helper continues, helper says, helper ends, parent follows, parent ends",
        );
        turn_events(&mut peer, &thread, turn);
        let rec = resume(&mut peer, &thread);
        assert_eq!(
            rec["turns"][1]["subagents"][0]["messages"][0]["text"], "Still here. ",
            "restart={restart}: {rec}"
        );
        for index in 0..2 {
            assert_eq!(rec["turns"][index]["subagents"][0]["state"], "done", "{rec}");
        }
    }
}

#[test]
fn goal_shutdown_codex_follows_the_turn_that_gave_a_helper_new_work() {
    let cases: [&[&str]; 6] = [
        &["helper continues, parent waited, parent follows, parent ends"],
        &["helper continues, parent follows, parent ends"],
        &["parent waited, helper continues, parent follows, parent ends"],
        &["helper starts, parent follows, parent ends"],
        &["parent follows, parent ends", "helper continues, parent ends"],
        &["parent follows, helper continues, parent ends"],
    ];
    for (steps, restart) in cases.into_iter().flat_map(|steps| [(steps, false), (steps, true)]) {
        let (dir, mut lever, mut peer, thread) = helped(&["helper starts, helper ends, parent ends"]);
        if restart {
            lever.kill_and_wait();
            lever = start(&dir.0);
            peer = handshake(&lever.person);
            call(&mut peer, json!({"op":"instances"}));
            call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        }
        for step in steps {
            let (_, turn) = send(&mut peer, Some(&thread), &format!("network: {step}"));
            turn_events(&mut peer, &thread, turn);
        }
        let rec = resume(&mut peer, &thread);
        assert_eq!(
            rec["turns"][0]["subagents"][0]["state"], "done",
            "{steps:?} {restart}: {rec}"
        );
        assert_eq!(
            rec["turns"][1]["subagents"][0]["state"], "working",
            "{steps:?} {restart}: {rec}"
        );
        assert!(rec["turns"][2]["subagents"][0].is_null(), "{rec}");
        let (_, turn) = send(&mut peer, Some(&thread), "network: helper ends, parent ends");
        turn_events(&mut peer, &thread, turn);
        let rec = resume(&mut peer, &thread);
        assert_eq!(rec["turns"][1]["subagents"][0]["state"], "done", "{rec}");
    }
}

#[test]
fn goal_shutdown_the_launcher_assigns_the_whole_codex_branch_even_after_an_inner_input() {
    let steps = [
        "mentioned",
        "after",
        "before",
        "unclaimed",
        "named",
        "prompted",
        "unnamed",
        "delayed",
    ];
    for (step, restart) in steps.into_iter().flat_map(|step| [(step, true), (step, false)]) {
        let reused = matches!(step, "mentioned" | "before" | "after" | "delayed");
        let first = if reused {
            "helper starts, nested earlier, helper ends, parent ends"
        } else {
            "helper starts, helper ends, parent ends"
        };
        let (dir, mut lever, mut peer, thread) = helped(&[first]);
        if restart {
            lever.kill_and_wait();
            lever = start(&dir.0);
            peer = handshake(&lever.person);
            call(&mut peer, json!({"op":"instances"}));
            call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        }
        let events = if step == "mentioned" {
            "helper continues, nested appears, parent follows, nested before, parent ends".into()
        } else if step == "delayed" {
            "helper continues, nested send, parent follows, nested delayed, parent ends".into()
        } else {
            format!("helper continues, nested {step}, parent follows, parent ends")
        };
        let (_, turn) = send(&mut peer, Some(&thread), &format!("network: {events}"));
        turn_events(&mut peer, &thread, turn);
        let record = resume(&mut peer, &thread);
        let turns = &record["turns"];
        let previous = turns[0]["subagents"].as_array().unwrap();
        assert_eq!(
            previous.len(),
            if reused { 2 } else { 1 },
            "{step} restart={restart} {record}"
        );
        assert!(
            previous.iter().all(|sub| sub["state"] == "done"),
            "{step} restart={restart} {record}"
        );
        let branch = turns[1]["subagents"].as_array().unwrap();
        assert_eq!(branch.len(), 2, "{step} restart={restart} {record}");
        assert!(
            branch.iter().all(|sub| sub["state"] == "working"),
            "{step} restart={restart} {record}"
        );
        assert_eq!(
            branch[1]["messages"][0]["text"], "Read.",
            "{step} restart={restart} {record}"
        );
    }
}

#[test]
fn goal_shutdown_watching_a_restored_helper_does_not_claim_its_next_run() {
    let (dir, mut lever, peer, thread) = helped(&["helper starts, nested earlier, helper ends, parent ends"]);
    drop(peer);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let (_, turn) = send(
        &mut peer,
        Some(&thread),
        "network: helper continues, nested watched, parent follows, nested unprompted, parent ends",
    );
    turn_events(&mut peer, &thread, turn);
    let rec = resume(&mut peer, &thread);
    let earlier = &rec["turns"][0]["subagents"];
    assert_eq!(earlier[1]["state"], "done", "{rec}");
    assert_eq!(earlier[1]["messages"][0]["text"], "Read.", "{rec}");
    assert_eq!(earlier[2]["state"], "working", "{rec}");
    assert_eq!(earlier[2]["messages"][0]["text"], "Read.", "{rec}");
    assert_eq!(rec["turns"][1]["subagents"].as_array().unwrap().len(), 1, "{rec}");
}

#[test]
fn goal_shutdown_a_helper_can_set_a_wait_only_after_its_sender_is_confirmed() {
    let (_dir, _lever, mut peer, thread) = helped(&["helper starts, helper ends, parent ends"]);
    let (_, turn) = send(
        &mut peer,
        Some(&thread),
        "network: helper continues, helper lists, helper expired, helper asks, helper schedules, parent follows, helper schedules, parent ends",
    );
    let mut asked = 0;
    loop {
        let msg = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("done" | "failed"))
                || (v["event"] == "request" && v["state"] == "waiting")
        });
        if msg["event"] != "request" {
            assert_eq!(msg["event"], "done", "{msg}");
            break;
        }
        assert_eq!(msg["title"], "set_wait", "{msg}");
        asked += 1;
        assert_eq!(msg["turn"], turn, "{msg}");
        let response = call(
            &mut peer,
            json!({"op":"answer","thread":thread,"request":msg["request"],"answer":"once"}),
        );
        assert_eq!(response["reply"], "ok", "{msg} {response}");
    }
    let history = resume(&mut peer, &thread);
    let sub = &history["turns"][1]["subagents"][0];
    let answer: String = sub["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(asked, 1, "{history}");
    assert_eq!(answer, "retryrestrictedretrydeclinedscheduled", "{history}");
    assert_eq!(
        call(&mut peer, json!({"op":"waits"}))["waits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn goal_shutdown_an_unconfirmed_helper_cannot_gain_authority_by_restarting() {
    let (dir, mut lever, mut peer, thread) = helped(&["helper starts, helper ends, parent ends"]);
    send(&mut peer, Some(&thread), "network: helper continues, helper says");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "working");
    drop(peer);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let (_, turn) = send(
        &mut peer,
        Some(&thread),
        "network: helper continues, parent ends, helper lists, helper ends",
    );
    turn_events(&mut peer, &thread, turn);
    let mut history = Value::Null;
    crate::common::wait_until("the restored helper to finish", || {
        history = resume(&mut peer, &thread);
        history["turns"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|t| t["subagents"].as_array().into_iter().flatten())
            .any(|s| s["state"] == "done" && s["messages"][0]["text"].is_string())
    });
    let runs: Vec<_> = history["turns"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["subagents"].as_array().into_iter().flatten())
        .collect();
    assert_eq!(runs.len(), 3, "{history}");
    assert_eq!(runs[0]["state"], "done", "{history}");
    assert_eq!(runs[1]["state"], "interrupted", "{history}");
    assert_eq!(runs[2]["messages"][0]["text"], "retry", "{history}");
    let (_, turn) = send(
        &mut peer,
        Some(&thread),
        "network: parent follows, helper continues, helper says, parent ends",
    );
    turn_events(&mut peer, &thread, turn);
    let record = resume(&mut peer, &thread);
    let latest = &record["turns"].as_array().unwrap().last().unwrap()["subagents"][0];
    assert_eq!(latest["state"], "working", "{record}");
    assert_eq!(latest["messages"][0]["text"], "Still here. ", "{record}");
}

#[test]
fn goal_shutdown_a_codex_wake_after_restart_without_new_input_keeps_its_previous_turn() {
    for wake in ["helper continues", "helper starts"] {
        let (dir, mut lever, _, thread) = helped(&["helper starts, helper ends, parent ends"]);
        lever.kill_and_wait();
        lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        call(&mut peer, json!({"op":"instances"}));
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        let (_, turn) = send(
            &mut peer,
            Some(&thread),
            &format!("network: {wake}, parent waited, helper says, parent ends"),
        );
        turn_events(&mut peer, &thread, turn);
        let record = resume(&mut peer, &thread);
        let turns = &record["turns"];
        assert_eq!(turns[0]["subagents"][0]["state"], "done", "{wake} {record}");
        assert_eq!(turns[0]["subagents"][1]["state"], "working", "{wake} {record}");
        assert_eq!(
            turns[0]["subagents"][1]["messages"][0]["text"], "Still here. ",
            "{wake} {record}"
        );
        assert!(turns[1]["subagents"][0].is_null(), "{wake} {record}");
    }
}

#[test]
fn a_failed_helper_that_gets_more_to_do_works_again_until_it_ends() {
    let (_dir, _lever, mut peer, thread) = helped(&["helper starts, parent ends, helper offline, helper offline"]);
    assert_eq!(helper_ends(&mut peer, &thread)["state"], "failed");
    let (_, turn) = send(&mut peer, Some(&thread), "network: helper continues, parent ends");
    turn_events(&mut peer, &thread, turn);
    let record = resume(&mut peer, &thread);
    let runs = &record["turns"][0]["subagents"];
    assert_eq!(runs[0]["state"], "failed", "{record}");
    assert_ne!(runs[0]["subagent"], runs[1]["subagent"], "{record}");
    assert_eq!(runs[1]["state"], "working", "{record}");
    assert!(runs[1].get("error").is_none(), "{record}");
    assert!(record["turns"][1]["subagents"][0].is_null(), "{record}");
    let (_, turn) = send(&mut peer, Some(&thread), "network: helper ends, parent ends");
    turn_events(&mut peer, &thread, turn);
    crate::common::wait_until("the second run to finish", || {
        let after = resume(&mut peer, &thread);
        let completed = &after["turns"][0]["subagents"];
        assert_eq!(completed[0], runs[0], "{after}");
        assert_eq!(completed[1]["subagent"], runs[1]["subagent"], "{after}");
        completed[1]["state"] == "done"
    });
}

#[test]
fn what_a_helper_says_is_not_the_parents_model_answering_and_retry_does_not_wait_for_it() {
    let (dir, _lever, mut peer, thread) = helped(&["helper starts, parent offline, helper says, parent offline"]);
    assert_eq!(helper_ends(&mut peer, &thread)["state"], "stopped");
    assert_eq!(interrupts(&dir), "helper\nparent\n");
    let turn = resume(&mut peer, &thread)["turns"][0].clone();
    assert_eq!(turn["failure"]["cause"], "unreachable", "{turn}");
    let again = json!({"op":"send","thread":thread,"text":"","retry":{"turn":1,"repeat":true}});
    assert_eq!(call(&mut peer, again)["turn"], 2);
}

#[test]
fn a_helper_that_starts_before_codex_names_it_is_stopped_with_its_parent() {
    let (dir, _lever, mut peer, thread) = helped(&["helper races, parent offline, parent offline"]);
    assert_eq!(helper_ends(&mut peer, &thread)["state"], "stopped");
    assert_eq!(interrupts(&dir), "helper\nparent\n");
}

#[test]
fn each_turn_counts_its_own_notices_and_ends_only_the_helpers_it_started() {
    let (dir, _lever, mut peer, thread) = helped(&[
        "helper starts, parent offline, parent ends",
        "parent offline, parent ends",
        "parent offline, parent offline",
    ]);
    let record = resume(&mut peer, &thread);
    let states: Vec<_> = record["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|turn| &turn["state"])
        .collect();
    assert_eq!(states, ["done", "done", "failed"], "{record}");
    assert_eq!(record["turns"][0]["subagents"][0]["state"], "working", "{record}");
    assert_eq!(interrupts(&dir), "parent\n");
}

#[test]
fn a_helper_the_person_stops_is_stopped_even_without_a_network() {
    let (dir, _lever, mut peer, thread) = helped(&["helper starts, parent ends, helper offline"]);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    let helper = helper_ends(&mut peer, &thread);
    assert_eq!(helper["state"], "stopped", "{helper}");
    assert!(helper.get("error").is_none(), "{helper}");
    assert_eq!(interrupts(&dir), "helper\n");
}

#[test]
fn what_codex_reports_about_a_failed_turn_becomes_its_cause_and_its_words_are_kept() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let http = |kind: &str, status: Value| json!({kind: {"httpStatusCode": status}});
    for (info, message, cause) in [
        (
            json!("usageLimitExceeded"),
            "You’ve hit your usage limit.",
            json!("usage-limit"),
        ),
        (
            json!("modelNotFound"),
            "The model `x` does not exist.",
            json!("model-unavailable"),
        ),
        (
            json!("serverOverloaded"),
            "Selected model is at capacity.",
            json!("model-unavailable"),
        ),
        (
            http("httpConnectionFailed", json!(401)),
            REFUSED,
            json!("not-signed-in"),
        ),
        (
            http("httpConnectionFailed", json!(429)),
            "Too many requests",
            json!("rate-limited"),
        ),
        (json!("other"), LOST, json!("unreachable")),
        (json!("other"), "The network printer is out of paper.", Value::Null),
        (
            json!("internalServerError"),
            "We’re currently experiencing high demand.",
            Value::Null,
        ),
        (
            http("httpConnectionFailed", json!(403)),
            "unexpected status 403",
            Value::Null,
        ),
        (json!({"aLaterKind":{}}), "Something new", Value::Null),
    ] {
        let error = json!({"message":message,"codexErrorInfo":info,"additionalDetails":null,"misalignment":null});
        std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
        let (thread, turn) = send(&mut peer, None, "refused by the Model");
        let events = turn_events(&mut peer, &thread, turn);
        let failed = events.last().unwrap();
        assert_eq!(failed["message"], message, "{failed}");
        assert_eq!(failed["failure"]["cause"], cause, "{failed}");
    }
}

#[test]
fn usage_limit_reset_uses_the_last_exhausted_codex_window_only_for_a_plan_limit() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let window = |used, at| json!({"usedPercent":used, "resetsAt":at});
    for (info, cause, primary, secondary, reset) in [
        (
            "usageLimitExceeded",
            "usage-limit",
            window(100, at),
            window(30, at + 600),
            json!(at),
        ),
        (
            "usageLimitExceeded",
            "usage-limit",
            window(100, at),
            window(100, at + 600),
            json!(at + 600),
        ),
        (
            "usageLimitExceeded",
            "usage-limit",
            window(20, at),
            window(99, at + 600),
            Value::Null,
        ),
        (
            "usageLimitExceeded",
            "usage-limit",
            window(100, 1),
            Value::Null,
            Value::Null,
        ),
        (
            "rateLimitExceeded",
            "rate-limited",
            window(100, at),
            Value::Null,
            Value::Null,
        ),
        (
            "apiKeySpendLimitExceeded",
            "usage-limit",
            window(100, at),
            Value::Null,
            Value::Null,
        ),
    ] {
        let error = json!({"message":"Try later", "codexErrorInfo":info});
        let limits = json!({"primary":primary, "secondary":secondary});
        std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
        std::fs::write(dir.0.join("turn-limits"), limits.to_string()).unwrap();
        let (thread, turn) = send(&mut peer, None, "refused by the Model");
        let events = turn_events(&mut peer, &thread, turn);
        let failed = events.last().unwrap();
        assert_eq!(failed["failure"]["cause"], cause, "{failed}");
        assert_eq!(failed["failure"]["resets_at"], reset, "{failed}");
        assert_eq!(resume(&mut peer, &thread)["turns"][0]["failure"], failed["failure"]);
    }
}

#[test]
fn usage_limit_reset_codex_gateway_spend_uses_its_own_cap_and_never_a_rolling_window() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let error = json!({"message":"Spend cap reached", "codexErrorInfo":"gatewaySpendLimitExceeded"});
    std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
    for remaining in [0, 40] {
        let limits = json!({
            "primary":{"usedPercent":100, "resetsAt":at + 7200},
            "spendControlReached":true, "individualLimit":{"limit":"100","remainingPercent":remaining,"resetsAt":at}
        });
        std::fs::write(dir.0.join("turn-limits"), limits.to_string()).unwrap();
        let (thread, turn) = send(&mut peer, None, "refused by the Model");
        let failed = turn_events(&mut peer, &thread, turn).pop().unwrap();
        assert_eq!(failed["failure"]["cause"], "usage-limit", "{failed}");
        assert_eq!(failed["failure"]["resets_at"], json!((remaining == 0).then_some(at)));
    }
}

#[test]
fn a_failed_assignment_is_not_the_persons_to_send_again_but_a_later_question_is() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "first", "no network"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "failed");
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0]["failure"]["cause"], "unreachable", "{record}");
    assert!(record["turns"][0].get("retry").is_none(), "{record}");
    assert_eq!(retry(&mut peer, child, 1)["code"], "refused");
    let asked = call(&mut peer, json!({"op":"send","thread":child,"text":"network lost"}));
    assert_eq!(asked["turn"], 2, "{asked}");
    turn_events(&mut peer, child, 2);
    let refused = retry(&mut peer, child, 2);
    assert_eq!(refused["code"], "may-repeat", "{refused}");
}

fn register_other_folder(peer: &mut UnixStream, dir: &Path) {
    let other = dir.join("Book");
    std::fs::create_dir(&other).unwrap();
    let opened = call(peer, json!({"op":"open-project","path":other}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
}

enum FolderCheck {
    Project,
    ImageRule,
    CheckedQueue,
    MixedQueue,
    NamedQueue,
}

#[test]
fn usage_limit_root_move_keeps_the_models_loaded_for_the_confirmed_destination() {
    move_at_root(FolderCheck::Project);
}

#[test]
fn usage_limit_root_move_with_an_image_rule_and_no_registered_project() {
    move_at_root(FolderCheck::ImageRule);
}

#[test]
fn usage_limit_root_move_with_a_checked_queue_after_the_image_rule_is_removed() {
    move_at_root(FolderCheck::CheckedQueue);
}

#[test]
fn usage_limit_root_move_preserves_a_checked_message_behind_an_unchecked_one() {
    move_at_root(FolderCheck::MixedQueue);
}

#[test]
fn usage_limit_root_move_delivers_a_checked_named_delegate_after_the_rule_is_removed() {
    move_at_root(FolderCheck::NamedQueue);
}

fn refused_at_root(peer: &mut UnixStream, dir: &Path, check: FolderCheck) -> String {
    let error = json!({"message":"Out of requests","codexErrorInfo":"usageLimitExceeded"});
    std::fs::write(dir.join("turn-error"), error.to_string()).unwrap();
    let other = dir.join("Book");
    let rules = json!([{"folder":other,"image_generation":{"mode":"off"}}]);
    if matches!(check, FolderCheck::Project) {
        register_other_folder(peer, dir);
    } else {
        std::fs::create_dir(&other).unwrap();
        let saved = call(
            peer,
            json!({"op":"set-project-capabilities","expected":[],"projects":rules}),
        );
        assert_eq!(saved["project_capabilities"], rules, "{saved}");
        assert_eq!(call(peer, json!({"op":"projects"}))["projects"], json!([]));
    }
    let named = matches!(check, FolderCheck::NamedQueue);
    if named {
        let models = call(peer, json!({"op":"models","instance":"second","cwd":"/"}));
        assert_eq!(models["reply"], "models", "{models}");
    }
    let queued = named || matches!(check, FolderCheck::CheckedQueue | FolderCheck::MixedQueue);
    if queued {
        std::fs::write(dir.join("hold-error"), "").unwrap();
    }
    let sent = call(
        peer,
        json!({"op":"send","cwd":"/","instance":"fixture","mode":"read-only","text":"refused by the Model"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    if queued {
        crate::common::wait_until("the first prompt", || dir.join("turn-started").exists());
        if matches!(check, FolderCheck::MixedQueue) {
            let first = call(peer, json!({"op":"send","thread":thread,"text":"First question"}));
            assert_eq!(first["reply"], "queued", "{first}");
        }
        let mut question = json!({"op":"send","thread":thread,"text":"Next question"});
        if named {
            question["delegate"] =
                json!({"kind":"exact","access":"commands","instance":"second","model":"fixture","effort":"high"});
        }
        let next = call(peer, question);
        assert_eq!(next["reply"], "queued", "{next}");
        std::fs::write(dir.join("release"), "").unwrap();
    }
    let failed = turn_events(peer, thread, 1).pop().unwrap();
    assert_eq!(failed["failure"]["cause"], "usage-limit", "{failed}");
    if queued {
        let removed = call(
            peer,
            json!({"op":"set-project-capabilities","expected":rules,"projects":[]}),
        );
        assert_eq!(removed["reply"], "capability-status", "{removed}");
    }
    let original = resume(peer, thread);
    if queued {
        assert_eq!(original["turns"][0]["queued"][0]["state"], "queued", "{original}");
    }
    thread.to_owned()
}

fn mark_first_unchecked(lever: &RunningLever, thread: &str) {
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    assert_eq!(db.execute(
            "UPDATE meta SET value='null' WHERE key='queued_folder:' || (SELECT id FROM queued WHERE thread_id=?1 ORDER BY seq LIMIT 1)",
            [thread],
        ).unwrap(), 1);
}

#[test]
fn usage_limit_root_retry_after_restart_delivers_a_checked_message_behind_an_unchecked_one() {
    let dir = TempDir::new();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let thread = refused_at_root(&mut peer, &dir.0, FolderCheck::MixedQueue);
    mark_first_unchecked(&lever, &thread);
    lever.kill_and_wait();
    std::fs::write(dir.0.join("with-forks"), "").unwrap();
    std::fs::write(dir.0.join("side-answer"), "Finished the backup.").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    crate::claude_code::wait_for_instance_state(&mut peer, "fixture", "signed-in");
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":thread,"retry":{"turn":1,"repeat":true}}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    let events = turn_events(&mut peer, &thread, 2);
    assert_eq!(text_of(&events), "Finished the backup.", "{events:?}");
    crate::common::wait_until("both queued questions after the retry", || {
        let turns = &resume(&mut peer, &thread)["turns"];
        turns[2]["message"] == "First question" && turns[3]["message"] == "Next question"
    });
}

fn move_at_root(check: FolderCheck) {
    let dir = TempDir::new();
    let account = dir.0.join("second");
    std::fs::create_dir(&account).unwrap();
    std::fs::write(account.join("with-forks"), "").unwrap();
    std::fs::write(account.join("side-answer"), "Finished the backup.").unwrap();
    std::fs::write(account.join("record-parent"), "").unwrap();
    let second = codex_instance("second", "Second", &account);
    let lever = start_with_instances(&dir.0, vec![second]);
    let mut peer = handshake(&lever.person);
    crate::claude_code::wait_for_instance_state(&mut peer, "second", "signed-in");
    let mixed = matches!(check, FolderCheck::MixedQueue);
    let named = matches!(check, FolderCheck::NamedQueue);
    let thread = refused_at_root(&mut peer, &dir.0, check);
    let thread = thread.as_str();
    if mixed {
        mark_first_unchecked(&lever, thread);
    }
    let original = resume(&mut peer, thread);
    let models = call(&mut peer, json!({"op":"models","instance":"second","cwd":"/"}));
    assert_eq!(models["reply"], "models", "{models}");
    let choice = json!({"op":"send","thread":thread,"retry":{"turn":1,"repeat":true,
        "move_to":{"instance":"second","model":"fixture","cwd":"/","mode":original["mode"]}}});
    let moved = call(&mut peer, choice.clone());
    assert_eq!(moved["turn"], 2, "{moved}");
    let events = turn_events(&mut peer, thread, 2);
    assert_eq!(text_of(&events), "Finished the backup.", "{events:?}");
    assert_eq!(call(&mut peer, choice)["code"], "refused");
    let record = resume(&mut peer, thread);
    assert_eq!(record["cwd"], "/");
    assert_eq!(record["instance"], "second");
    assert_eq!(record["turns"][1]["message"], "refused by the Model");
    if mixed {
        crate::common::wait_until("both queued questions after the move", || {
            let turns = &resume(&mut peer, thread)["turns"];
            turns[2]["message"] == "First question" && turns[3]["message"] == "Next question"
        });
    }
    if named {
        crate::common::wait_until("the named message after the move", || {
            let record = resume(&mut peer, thread);
            assert_ne!(record["turns"][0]["queued"][0]["state"], "dropped", "{record}");
            record["turns"][2]["state"] == "done"
        });
        let record = resume(&mut peer, thread);
        assert_eq!(record["turns"].as_array().unwrap().len(), 3, "{record}");
        assert_eq!(record["turns"][2]["message"], "Next question");
        assert_eq!(record["turns"][2]["delegate"]["instance"], "second");
    }
    let prompts = super::side::prompts(&account);
    assert_eq!(
        prompts
            .iter()
            .filter(|blocks| blocks.iter().any(|text| text.contains("refused by the Model")))
            .count(),
        1,
        "{prompts:?}"
    );
}

#[test]
fn a_read_only_child_at_root_can_take_a_second_message_with_a_project_registered() {
    read_only_follow_up_at_root(FolderCheck::Project);
}

#[test]
fn usage_limit_another_checked_queue_does_not_block_a_read_only_follow_up() {
    read_only_follow_up_at_root(FolderCheck::CheckedQueue);
}

fn read_only_follow_up_at_root(check: FolderCheck) {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), Path::new("/"));
    if matches!(check, FolderCheck::Project) {
        register_other_folder(&mut peer, &dir.0);
    } else {
        refused_at_root(&mut peer, &dir.0, check);
    }
    let models = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/"}));
    assert_eq!(models["reply"], "models", "{models}");
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, limited_task(&parent, "root", "Private review"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let ended = task_ended(&mut watcher, &receipt);
    assert_eq!(ended["state"], "done", "{ended}");
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Private review"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    let events = turn_events(&mut peer, child, 2);
    assert_eq!(text_of(&events), "Independent answer", "{events:?}");
    let record = resume(&mut peer, child);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["cwd"], "/");
}

#[test]
fn usage_limit_another_checked_queue_does_not_drop_a_named_delegate() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), Path::new("/"));
    let busy = call(&mut peer, json!({"op":"send","thread":parent,"text":"until released"}));
    assert_eq!(busy["turn"], 2, "{busy}");
    let queued = call(
        &mut peer,
        json!({"op":"send","thread":parent,"text":"Review the report",
            "delegate":{"kind":"exact","access":"commands","instance":"fixture","model":"fixture","effort":"high"}}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let mut other = handshake(&lever.person);
    let refused = refused_at_root(&mut other, &dir.0, FolderCheck::CheckedQueue);
    std::fs::write(dir.0.join(format!("release-{parent}")), "").unwrap();
    turn_events(&mut peer, &parent, 2);
    crate::common::wait_until("the named delegate message to leave the queue", || {
        let record = resume(&mut peer, &parent);
        let state = &record["turns"][1]["queued"][0]["state"];
        assert_ne!(state, "dropped", "{record}");
        record["turns"][2]["answer"] == "answered"
    });
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len(), 3, "{record}");
    assert_eq!(record["turns"][2]["message"], "Review the report");
    assert_eq!(record["turns"][2]["delegate"]["instance"], "fixture");
    assert_eq!(resume(&mut other, &refused)["turns"][0]["queued"][0]["state"], "queued");
}

#[test]
fn usage_limit_move_checks_the_destination_and_preserves_auto_and_the_working_folder() {
    let dir = TempDir::new();
    let script = crate::common::write_script(
        &dir.0,
        &json!({
            "version":"2.1.345",
            "rules":[{"contains":"refused by the Model","steps":[{"step":"text","text":"Finished the backup."}]}]
        }),
    );
    let claude = crate::thread_moves::claude_instance("claude", "Claude Code", &dir.0.join("account"), &script, None);
    let signed_out =
        crate::claude_code::claude_instance_json("other", "Other", &script, None, Some(&dir.0.join("empty")));
    let lever = start_with_instances(&dir.0, vec![claude, signed_out]);
    let mut peer = handshake(&lever.person);
    crate::claude_code::wait_for_instance_state(&mut peer, "claude", "signed-in");
    let models = call(&mut peer, json!({"op":"models","instance":"claude","cwd":"/tmp"}));
    let model = models["models"][0]["id"].as_str().unwrap();
    let error = json!({"message":"Out of requests","codexErrorInfo":"usageLimitExceeded"});
    std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
    let (thread, turn) = send(&mut peer, None, "refused by the Model");
    let failed = turn_events(&mut peer, &thread, turn).pop().unwrap();
    assert_eq!(failed["failure"]["cause"], "usage-limit", "{failed}");
    let original = resume(&mut peer, &thread);
    assert_eq!(original["mode"], "workspace-write+automatic");
    let choice = json!({
        "op":"send", "thread":thread,
        "retry":{"turn":turn, "move_to":{
            "instance":"claude","model":model,"cwd":original["cwd"],"mode":original["mode"]
        }}
    });
    for (field, wrong) in [
        ("instance", "fixture"),
        ("instance", "other"),
        ("model", "missing"),
        ("cwd", "/"),
        ("mode", "full-access"),
    ] {
        let mut stale = choice.clone();
        stale["retry"]["move_to"][field] = json!(wrong);
        let refused = call(&mut peer, stale);
        assert_eq!(refused["code"], "refused", "{field} {refused}");
    }
    let mut timed = choice.clone();
    timed["retry"]["at"] = json!(1);
    assert_eq!(call(&mut peer, timed)["code"], "invalid-request");
    let before = resume(&mut peer, &thread);
    assert_eq!(before["instance"], "fixture");
    assert_eq!(before["turns"].as_array().unwrap().len(), 1);
    let sent = call(&mut peer, choice.clone());
    assert_eq!(sent["turn"], 2, "{sent}");
    let events = turn_events(&mut peer, &thread, 2);
    assert_eq!(text_of(&events), "Finished the backup.", "{events:?}");
    assert_eq!(call(&mut peer, choice)["code"], "refused");
    let after = resume(&mut peer, &thread);
    assert_eq!(after["instance"], "claude");
    assert_eq!(after["mode"], "auto");
    assert_eq!(after["cwd"], original["cwd"]);
    assert_eq!(after["model"], model);
    assert_eq!(after["moves"].as_array().unwrap().len(), 1);
    assert_eq!(after["turns"].as_array().unwrap().len(), 2);
    assert_eq!(after["turns"][1]["message"], original["turns"][0]["message"]);
}
