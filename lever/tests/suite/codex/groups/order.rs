use super::real_client::{PATIENCE, PLAIN_CALLS, ready_when, real_codex};
use super::recovery::{decision, tasks, terminal};
use super::*;
use crate::common::{refuse_writes, wait_until};

const NAMES: [&str; 3] = ["Check the API", "Check the tests", "Write the summary"];

fn ordered(briefs: [&str; 3], after: [&[u32]; 3]) -> Value {
    let mut request = give("ordered", &briefs);
    for (index, after) in after.iter().enumerate() {
        let assignment = &mut request["arguments"]["assignments"][index];
        assignment["purpose"] = json!(NAMES[index]);
        assignment["after"] = json!(after);
    }
    request
}

fn summary_of_two() -> Value {
    ordered(["part 1", "part 2", "part 3"], [&[], &[], &[1, 2]])
}

fn on_other(mut request: Value, index: usize) -> Value {
    request["arguments"]["assignments"][index]["instance"] = json!("other");
    request
}

fn accepted(dir: &Path, peer: &mut UnixStream, parent: &str, request: &Value) -> (u64, Value) {
    let n = send_calls(dir, peer, parent, json!([request]));
    let receipt = tool_results(peer, parent, n)["replies"][0].clone();
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    (n, receipt)
}

fn other_harness(dir: &Path) -> (PathBuf, Vec<Value>) {
    let home = dir.join("other");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("full"), "").unwrap();
    std::fs::write(home.join("workspace"), "example").unwrap();
    let instance = codex_instance("other", "Other", &home);
    (home, vec![instance])
}

fn with_other_harness(dir: &Path, instances: &[Value]) -> (RunningLever, UnixStream, String) {
    let (lever, mut peer, parent) = delegate_parent_with_instances(dir, instances.to_vec());
    let models = call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    assert_eq!(models["reply"], "models", "{models}");
    (lever, peer, parent)
}

fn until_state(peer: &mut UnixStream, parent: &str, index: usize, state: &str) -> Value {
    let mut rows = Value::Null;
    wait_until(&format!("task {} to be {state}", index + 1), || {
        rows = tasks(peer, parent);
        rows[index]["state"] == state
    });
    rows
}

fn turns(peer: &mut UnixStream, thread: &str) -> usize {
    resume(peer, thread)["turns"].as_array().unwrap().len()
}

fn release(home: &Path, part: usize) {
    wait_until("the delegate to be at work", || {
        home.join(format!("ready-{part}")).exists()
    });
    std::fs::write(home.join(format!("release-{part}")), "").unwrap();
}

fn times_sent(home: &Path, brief: &str) -> usize {
    let sent = std::fs::read_to_string(home.join("reviews")).unwrap_or_default();
    sent.lines().filter(|line| *line == brief).count()
}

fn states(results: &[Value]) -> Vec<&str> {
    results.iter().map(|result| result["state"].as_str().unwrap()).collect()
}

fn answers_given(home: &Path) -> Vec<Value> {
    let guides = std::fs::read_to_string(home.join("guides")).unwrap();
    let work: Vec<Value> = serde_json::from_str(guides.lines().last().unwrap()).unwrap();
    work.iter().map(|task| task["answer"].clone()).collect()
}

fn reports_in_order(results: &[Value], receipt: &Value) {
    assert_eq!(states(results), ["done"; 3], "{results:?}");
    for (index, result) in results.iter().enumerate() {
        assert_eq!(result["id"], receipt["tasks"][index]["task"], "{results:?}");
        assert_eq!(result["answer"], format!("Finding {}", index + 1), "{results:?}");
    }
}

#[test]
fn a_task_starts_once_when_both_before_it_have_ended_in_either_order_and_one_report_has_all_three() {
    for [first, last] in [[1, 2], [2, 1]] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut person = handshake(&lever.person);
        let (n, receipt) = accepted(&dir.0, &mut peer, &parent, &summary_of_two());
        let given = receipt["tasks"].as_array().unwrap();
        assert!(given[2].get("child").is_none(), "{receipt}");
        assert_eq!(
            given[2]["after"],
            json!([given[0]["task"], given[1]["task"]]),
            "{receipt}"
        );
        release(&dir.0, first);
        let rows = until_state(&mut person, &parent, first - 1, "done");
        assert_eq!(rows[first - 1]["excerpt"], format!("Finding {first}"), "{rows}");
        assert_eq!(rows[2]["state"], "starting", "{rows}");
        assert!(rows[2].get("child").is_none(), "{rows}");
        assert_eq!(rows[2]["after"][first - 1]["state"], "done", "{rows}");
        assert_eq!(rows[2]["after"][last - 1]["state"], "working", "{rows}");
        let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
        let waits = format!("waiting to start · Waits for “{}” · ", NAMES[last - 1]);
        assert!(
            listed.contains("Parent waiting for results") && listed.contains(&waits),
            "{listed}"
        );
        let db = store(&lever);
        expect_delivery(&db, "collecting");
        assert_eq!(turns(&mut person, &parent) as u64, n);
        assert!(!dir.0.join("ready-3").exists());

        release(&dir.0, last);
        let rows = until_state(&mut person, &parent, 2, "working");
        assert!(rows[2].get("after").is_none(), "{rows}");
        assert_eq!(turns(&mut person, &parent) as u64, n);
        release(&dir.0, 3);
        reports_in_order(&report(&mut peer, &parent, n), &receipt);
        expect_delivery(&db, "delivered");
        assert_eq!(answers_given(&dir.0), ["Finding 1", "Finding 2"]);
        assert_eq!(times_sent(&dir.0, "part 3"), 1);
        assert_eq!(turns(&mut person, &parent) as u64, n + 1);
    }
}

#[test]
fn work_that_waits_starts_after_a_restart_once_the_person_decides_about_the_interrupted_task() {
    for (action, interrupted) in [("resume", 2), ("send-again", 1)] {
        let dir = TempDir::new();
        let (other, instances) = other_harness(&dir.0);
        let (mut lever, mut peer, parent) = with_other_harness(&dir.0, &instances);
        if action == "resume" {
            std::fs::write(other.join("hold-review"), "").unwrap();
        }
        let request = on_other(summary_of_two(), interrupted - 1);
        let (n, receipt) = accepted(&dir.0, &mut peer, &parent, &request);
        let ended = 3 - interrupted;
        release(&dir.0, ended);
        until_state(&mut peer, &parent, ended - 1, "done");
        let reached = if action == "resume" {
            other.join("checking-review")
        } else {
            other.join(format!("ready-{interrupted}"))
        };
        wait_until("the other delegate to be reached", || reached.exists());
        lever.kill_and_wait();

        let lever = start_with_instances(&dir.0, instances);
        let mut person = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, &parent);
        let rows = tasks(&mut person, &parent);
        assert_eq!(rows[interrupted - 1]["state"], "interrupted", "{rows}");
        assert_eq!(rows[2]["state"], "starting", "{rows}");
        let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
        let waits = format!("Waits for “{}”, which was interrupted", NAMES[interrupted - 1]);
        assert!(listed.contains(&waits), "{listed}");
        if action == "resume" {
            std::fs::remove_file(other.join("hold-review")).unwrap();
        }
        wait_until("the person's decision to be taken", || {
            let row = tasks(&mut person, &parent)[interrupted - 1].clone();
            let choice = decision(&parent, &row, json!({"kind":action,"task":row["id"]}));
            call(&mut person, choice)["reply"] == "ok"
        });
        assert!(!dir.0.join("ready-3").exists());
        release(&other, interrupted);
        release(&dir.0, 3);
        reports_in_order(&report(&mut drawer, &parent, n), &receipt);
        expect_delivery(&store(&lever), "delivered");
        assert_eq!(answers_given(&dir.0), ["Finding 1", "Finding 2"]);
        assert_eq!(times_sent(&dir.0, "part 3"), 1);
        assert_eq!(turns(&mut person, &parent) as u64, n + 1);
    }
}

#[test]
fn work_that_was_ready_when_lever_stopped_starts_by_itself_and_its_report_waits_for_the_person() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let db = store(&lever);
    refuse_writes(
        &db,
        "UPDATE OF state ON tasks WHEN OLD.state='starting' AND NEW.state='working'",
    );
    let (n, receipt) = accepted(&dir.0, &mut peer, &parent, &summary_of_two());
    for part in [1, 2] {
        release(&dir.0, part);
        until_state(&mut peer, &parent, part - 1, "done");
    }
    let rows = tasks(&mut peer, &parent);
    assert_eq!(rows[2]["state"], "starting", "{rows}");
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("waiting to start · Ready to start"), "{listed}");
    lever.kill_and_wait();
    db.execute_batch("DROP TRIGGER refused").unwrap();
    assert_eq!(times_sent(&dir.0, "part 3"), 0);

    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    release(&dir.0, 3);
    let rows = until_state(&mut person, &parent, 2, "done");
    for row in rows.as_array().unwrap() {
        assert_eq!(row["recovery"]["state"], "held", "{rows}");
    }
    expect_delivery(&db, "held");
    assert_eq!(turns(&mut person, &parent) as u64, n);
    let close = decision(&parent, &rows[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut person, close)["reply"], "ok");
    reports_in_order(&report(&mut drawer, &parent, n), &receipt);
    expect_delivery(&db, "delivered");
    assert_eq!(times_sent(&dir.0, "part 3"), 1);
    assert_eq!(turns(&mut person, &parent) as u64, n + 1);
}

fn only_the_unrelated_task_goes_on(dir: &Path, lever: &RunningLever, peer: &mut UnixStream, parent: &str, why: &str) {
    let rows = until_state(peer, parent, 1, "failed");
    let reason = format!("This task waited for “{}”, which {why}.", NAMES[0]);
    assert_eq!(rows[1]["error"], reason, "{rows}");
    assert_eq!(rows[1]["after"][0]["position"], 0, "{rows}");
    assert_eq!(rows[2]["state"], "working", "{rows}");
    let listed = terminal(dir, lever, &["tasks", parent], "", true);
    assert!(listed.contains("not started\n") && listed.contains(&reason), "{listed}");
    expect_delivery(&store(lever), "collecting");
}

fn unrelated_task_reports(results: &[Value], first: &str) {
    assert_eq!(states(results), [first, "failed", "done"], "{results:?}");
    assert_eq!(results[1]["prompt_sent"], false, "{results:?}");
    assert_eq!(results[2]["answer"], "Finding 3", "{results:?}");
}

#[test]
fn a_failed_task_ends_the_one_after_it_and_an_unrelated_one_still_finishes() {
    let dir = TempDir::new();
    let (other, instances) = other_harness(&dir.0);
    let (lever, mut peer, parent) = with_other_harness(&dir.0, &instances);
    std::fs::write(other.join("fail-finding"), "").unwrap();
    let request = ordered(["part 1", "part 2", "part 3"], [&[], &[1], &[]]);
    let (n, _) = accepted(&dir.0, &mut peer, &parent, &on_other(request, 0));
    let mut person = handshake(&lever.person);
    only_the_unrelated_task_goes_on(&dir.0, &lever, &mut person, &parent, "failed");
    release(&dir.0, 3);
    unrelated_task_reports(&report(&mut peer, &parent, n), "failed");
    assert_eq!(times_sent(&dir.0, "part 2"), 0);
    assert_eq!(turns(&mut person, &parent) as u64, n + 1);
}

#[test]
fn a_task_the_parent_stops_ends_the_one_after_it_and_an_unrelated_one_still_finishes() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let request = ordered(["wait", "part 2", "part 3"], [&[], &[1], &[]]);
    let (_, receipt) = accepted(&dir.0, &mut peer, &parent, &request);
    wait_until("the task to stop", || times_sent(&dir.0, "wait") == 1);
    let cancel = json!({"name":"cancel_task","arguments":{"task":receipt["tasks"][0]["task"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([cancel]));
    let stopped = tool_results(&mut peer, &parent, n);
    assert_eq!(stopped["replies"][0]["reply"], "ok", "{stopped}");
    let mut person = handshake(&lever.person);
    only_the_unrelated_task_goes_on(&dir.0, &lever, &mut person, &parent, "was stopped");
    release(&dir.0, 3);
    unrelated_task_reports(&report(&mut peer, &parent, n), "stopped");
    assert_eq!(times_sent(&dir.0, "part 2"), 0);
    assert_eq!(turns(&mut person, &parent) as u64, n + 1);
}

#[test]
fn an_order_that_runs_in_a_circle_or_leaves_the_request_is_refused_and_nothing_is_saved() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let briefs = ["part 1", "part 2", "part 3"];
    let circle = |from: u32, to: u32| {
        format!(
            "Assignment {from} can’t wait for assignment {to}. List each assignment after the ones it waits for, so \
             that none waits for itself."
        )
    };
    let cases = [
        (ordered(briefs, [&[2], &[1], &[]]), circle(1, 2)),
        (ordered(briefs, [&[], &[3], &[2]]), circle(2, 3)),
        (ordered(briefs, [&[], &[], &[1, 3]]), circle(3, 3)),
        (
            ordered(briefs, [&[], &[5], &[]]),
            "Assignment 2 waits for assignment 5, and this request has 3.".into(),
        ),
    ];
    let requests: Vec<_> = cases.iter().map(|(request, _)| request).collect();
    let n = send_calls(&dir.0, &mut peer, &parent, json!(requests));
    let result = tool_results(&mut peer, &parent, n);
    for (index, (_, refusal)) in cases.iter().enumerate() {
        assert_eq!(result["replies"][index], json!({"error":refusal}), "{result}");
    }
    let db = store(&lever);
    for (table, count) in [("threads", 1), ("task_groups", 0), ("tasks", 0), ("waiting_tasks", 0)] {
        let saved: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(saved, count, "{table}");
    }
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn an_order_given_to_a_stopped_parent_starts_no_work_for_a_report_it_will_not_get() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    let mut request = summary_of_two()["arguments"].clone();
    for (field, value) in [("op", json!("delegate")), ("thread", json!(parent)), ("turn", json!(1))] {
        request[field] = value;
    }
    let receipt = call(&mut peer, request);
    assert_eq!(
        receipt["tasks"][2]["refusal"], "This task was stopped before it started.",
        "{receipt}"
    );
    for part in [1, 2] {
        release(&dir.0, part);
        until_state(&mut peer, &parent, part - 1, "done");
    }
    let rows = tasks(&mut peer, &parent);
    assert_eq!(rows[2]["state"], "stopped", "{rows}");
    assert_eq!(times_sent(&dir.0, "part 3"), 0);
    expect_delivery(&store(&lever), "suppressed");
    assert_eq!(turns(&mut peer, &parent), 1);
}

#[test]
fn a_late_stop_of_an_earlier_turn_holds_ready_work_until_the_person_writes() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    accepted(&dir.0, &mut peer, &parent, &summary_of_two());
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":parent,"turn":1}))["reply"],
        "ok"
    );
    for part in [1, 2] {
        release(&dir.0, part);
        until_state(&mut peer, &parent, part - 1, "done");
    }
    let rows = tasks(&mut peer, &parent);
    assert_eq!(rows[2]["state"], "starting", "{rows}");
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("waiting to start · Ready to start"), "{listed}");
    send(&mut peer, Some(&parent), "Go on");
    until_state(&mut peer, &parent, 2, "working");
    release(&dir.0, 3);
    until_state(&mut peer, &parent, 2, "done");
    assert_eq!(times_sent(&dir.0, "part 3"), 1);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_starts_ready_work_after_a_restart_and_shows_its_model_both_answers() {
    let dir = TempDir::new();
    let work = dir.0.join("work");
    std::fs::create_dir(&work).unwrap();
    let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!("user"));
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut person = handshake(&lever.person);
    ready_when(&mut person, &work, "signed-in");
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":work,"instance":"real","model":PLAIN_CALLS,"mode":"unrestricted","text":"Plan the change"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut person, parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let db = store(&lever);
    refuse_writes(
        &db,
        "UPDATE OF state ON tasks WHEN OLD.state='starting' AND NEW.state='working'",
    );
    let assignments: Vec<_> = NAMES
        .iter()
        .zip([json!([]), json!([]), json!([1, 2])])
        .map(|(name, after)| json!({"instance":"real","model":PLAIN_CALLS,"effort":"high","brief":name,"purpose":name,"after":after}))
        .collect();
    let receipt = call(
        &mut person,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"ordered","report":"group","assignments":assignments}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    for index in [0, 1] {
        until_state(&mut person, parent, index, "done");
    }
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    db.execute_batch("DROP TRIGGER refused").unwrap();

    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    person.set_read_timeout(Some(PATIENCE)).unwrap();
    let rows = until_state(&mut person, parent, 2, "done");
    assert_eq!(rows[2]["mode"], "unrestricted", "{rows}");
    assert_eq!(turns(&mut person, parent), 1);
    let child = resume(&mut person, rows[2]["child"]["thread"].as_str().unwrap());
    let heard: Vec<String> = serde_json::from_str(child["turns"][0]["answer"].as_str().unwrap()).unwrap();
    let guide = heard.iter().find(|text| text.starts_with("<delegated-task>")).unwrap();
    let before: Vec<Value> = serde_json::from_str(guide.lines().last().unwrap()).unwrap();
    assert_eq!(before.len(), 2, "{guide}");
    for (index, task) in before.iter().enumerate() {
        assert_eq!(task["task"], receipt["tasks"][index]["task"], "{guide}");
        assert!(task["answer"].as_str().unwrap().contains(NAMES[index]), "{guide}");
    }
    let close = decision(parent, &rows[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut person, close)["reply"], "ok");
    wait_until("the parent to get the report", || {
        resume(&mut person, parent)["turns"][1]["state"] == "done"
    });
    let message = resume(&mut person, parent)["turns"][1]["message"].clone();
    let results: Vec<Value> = serde_json::from_str(message.as_str().unwrap().lines().last().unwrap()).unwrap();
    assert_eq!(states(&results), ["done"; 3], "{message}");
}
