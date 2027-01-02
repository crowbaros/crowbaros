use super::*;
use crate::codex::{send_calls, tool_results};

pub(super) fn miss_contact(origin: &mut Machine, task: &str) {
    let unavailable = TcpListener::bind(loopback()).unwrap().local_addr().unwrap();
    rejected(&mut origin.person, sync(&origin.thread, task, unavailable, false));
    let member = origin.tasks().into_iter().find(|row| row["id"] == task).unwrap();
    assert_eq!(member["fleet"]["unconfirmed"], true);
}

pub(super) fn cancel(origin: &mut Machine, arguments: Value) -> Value {
    let request = json!({"name":"cancel_task","arguments":arguments});
    let turn = send_calls(
        &origin.directory.0,
        &mut origin.person,
        &origin.thread,
        json!([request]),
    );
    tool_results(&mut origin.person, &origin.thread, turn)["replies"][0].take()
}

#[test]
fn cancel_task_distinguishes_unsent_unconfirmed_working_and_stopped_paired_members() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (group, tasks) = origin.start_group("one", vec![member(&pair, &owner, "wait")]);
    let task = &tasks[0];
    let args = json!({"task":task});
    let unsent = cancel(&mut origin, args.clone());
    assert!(owner.tasks().is_empty());
    miss_contact(&mut origin, task);
    let unknown = cancel(&mut origin, args.clone());
    let (_route, address) = owner.route(&pair);
    assert_eq!(origin.status(task, address, false).state, State::Working);
    let working = cancel(&mut origin, args.clone());
    let group_reply = cancel(&mut origin, json!({"group":group}));
    let stopping = cancel(&mut origin, args.clone());
    assert_eq!(owner.tasks()[0]["state"], "working");
    origin.status(task, address, false);
    owner.wait_for("stopped", 1);
    assert_eq!(origin.status(task, address, false).state, State::Stopped);
    let stopped = cancel(&mut origin, args);
    for answer in [unsent, unknown, working] {
        assert!(answer["error"].as_str().unwrap().contains("fleet stop"), "{answer}");
    }
    assert!(stopping["error"].as_str().unwrap().contains("fleet sync"), "{stopping}");
    assert_eq!(group_reply["reply"], "ok", "{group_reply}");
    assert!(
        group_reply["message"].as_str().unwrap().contains("fleet sync"),
        "{group_reply}"
    );
    assert!(
        stopped["error"].as_str().unwrap().contains("already ended"),
        "{stopped}"
    );
}

#[test]
fn closing_an_unconfirmed_group_stop_does_not_claim_the_owner_stopped() {
    use crowbar_protocol::lever::TaskSummary;

    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (group, tasks) = origin.start_group("one", vec![member(&pair, &owner, "wait")]);
    let task = &tasks[0];
    assert_eq!(origin.status(task, address, false).state, State::Working);
    drop(route);
    let stop = json!({"op":"stop-group","thread":origin.thread,"group":group});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    miss_contact(&mut origin, task);
    assert_eq!(close(&mut origin, task)["result"], "closed-task");
    origin.restart();
    let rows: Vec<TaskSummary> = origin
        .tasks()
        .into_iter()
        .map(|row| serde_json::from_value(row).unwrap())
        .collect();
    assert_eq!(owner.tasks()[0]["state"], "working");
    assert_eq!(TaskSummary::group_status(&rows), Some("Stop unconfirmed"));
}

#[test]
fn paired_stop_after_restarting_the_parent_keeps_both_unconfirmed_outcomes_visible() {
    use crowbar_protocol::lever::TaskSummary;

    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group(
        "both",
        vec![member(&pair, &owner, "wait"), member(&pair, &owner, "wait")],
    );
    for task in &tasks {
        assert_eq!(origin.status(task, address, false).state, State::Working);
    }
    drop(route);
    origin.restart();
    let stop = json!({"op":"stop","thread":origin.thread});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    let summaries = |origin: &mut Machine| -> Vec<TaskSummary> {
        origin
            .tasks()
            .into_iter()
            .map(|row| serde_json::from_value(row).unwrap())
            .collect()
    };
    let pending = summaries(&mut origin);
    assert_eq!(pending.len(), 2);
    assert!(origin.tasks().iter().all(|row| row["fleet"]["state"] == "stopping"));
    for task in &tasks {
        assert_eq!(close(&mut origin, task)["result"], "closed-task");
    }
    origin.restart();
    let closed = summaries(&mut origin);
    assert_eq!(closed.len(), 2);
    assert_eq!(owner.tasks().iter().filter(|row| row["state"] == "working").count(), 2);
    assert_eq!(
        (
            TaskSummary::group_status(&pending),
            TaskSummary::report_choice(&pending),
            TaskSummary::group_status(&closed)
        ),
        (Some("Stopping group"), None, Some("Stop unconfirmed"))
    );
    assert!(
        pending
            .iter()
            .zip(&closed)
            .all(|(before, after)| after.supersedes(before))
    );
}

#[test]
fn paired_stop_without_sync_still_counts_when_another_group_reports() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (group, first) = origin.start_group("first", vec![member(&pair, &owner, "wait")]);
    let (_, second) = origin.start_group("second", vec![member(&pair, &owner, "part 1")]);
    let active = origin.status(&first[0], address, false);
    assert_eq!(active.state, State::Working);
    let child = active.child.unwrap().thread;
    assert_eq!(origin.status(&second[0], address, false).state, State::Working);
    let stop = json!({"op":"stop-group","thread":origin.thread,"group":group});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    let mut watcher = handshake(&origin.lever.surface);
    resume(&mut watcher, &origin.thread);
    let sent = call(
        &mut origin.person,
        json!({"op":"send","thread":origin.thread,"text":"wait"}),
    );
    read_until(&mut watcher, |v| v["event"] == "text" && v["text"] == "waiting");
    owner.release(1);
    owner.wait_for("done", 1);
    assert_eq!(
        origin.status(&second[0], address, false).result.as_deref(),
        Some("Finding 1")
    );
    let note = read_until(&mut watcher, |v| v["event"] == "note");
    assert_eq!(note["turn"], sent["turn"]);
    let notices = std::fs::read_to_string(origin.directory.0.join("notices")).unwrap();
    let said: String = serde_json::from_str(notices.lines().last().unwrap()).unwrap();
    assert!(
        origin
            .tasks()
            .iter()
            .any(|r| r["id"] == first[0] && r["fleet"]["state"] == "stopping")
    );
    assert!(
        owner
            .tasks()
            .iter()
            .any(|r| r["child"]["thread"] == child && r["state"] == "working")
    );
    for text in [note["text"].as_str().unwrap(), &said] {
        assert!(text.contains("1 paired task has no final report."), "{text}");
        assert!(!text.contains("No other task is running."), "{text}");
    }
}

#[test]
fn closing_a_wait_reports_an_unknown_outcome_to_the_working_parent_and_the_person() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let mut first = member(&pair, &owner, "wait");
    first.work.purpose = None;
    let (_, tasks) = origin.start_group(
        "one",
        vec![first, member(&pair, &owner, "part 1"), member(&pair, &owner, "part 2")],
    );
    let task = &tasks[0];
    assert_eq!(origin.status(task, address, false).state, State::Working);
    miss_contact(&mut origin, task);
    let unavailable = TcpListener::bind(loopback()).unwrap().local_addr().unwrap();
    rejected(&mut origin.person, sync(&origin.thread, &tasks[1], unavailable, false));
    assert_eq!(origin.tasks()[1]["fleet"]["unconfirmed"], true);
    assert_eq!(origin.tasks()[2]["fleet"]["state"], "unsent");
    let mut watcher = handshake(&origin.lever.surface);
    resume(&mut watcher, &origin.thread);
    let sent = call(
        &mut origin.person,
        json!({"op":"send","thread":origin.thread,"text":"wait"}),
    );
    read_until(&mut watcher, |v| v["event"] == "text" && v["text"] == "waiting");
    assert_eq!(close(&mut origin, task)["result"], "closed-task");
    let note = read_until(&mut watcher, |v| v["event"] == "note");
    assert_eq!(note["turn"], sent["turn"]);
    let notices = std::fs::read_to_string(origin.directory.0.join("notices")).unwrap();
    let said: String = serde_json::from_str(notices.lines().last().unwrap()).unwrap();
    assert!(
        note["text"].as_str().unwrap().contains("The task for fixture on "),
        "{note}"
    );
    for message in [note["text"].as_str().unwrap(), &said] {
        assert!(message.contains("2 paired tasks have no final report."), "{message}");
        assert!(!message.contains("other tasks are still running"), "{message}");
        assert!(
            message.contains(&pair.peer.name) && message.contains(&pair.peer.id.0),
            "{message}"
        );
        assert!(
            message.to_lowercase().contains("unknown") && message.contains("may still be running"),
            "{message}"
        );
        assert!(
            !message.contains("gave out has ended") && !message.contains("failed"),
            "{message}"
        );
    }
    assert_eq!(owner.tasks()[0]["state"], "working");
}

#[test]
fn asking_for_a_decision_never_sends_or_retries_an_assignment() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("one", vec![member(&pair, &owner, "wait")]);
    let task = &tasks[0];
    let question = json!({"op":"fleet","action":"task-question","thread":origin.thread,"task":task,"address":address});
    let refused = call(&mut origin.person, question);
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("sent"), "{refused}");
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "unsent");
    assert!(owner.tasks().is_empty());
    miss_contact(&mut origin, task);
    let unknown = receipt(request(
        &mut origin.person,
        FleetRequest::TaskQuestion {
            thread: origin.thread.clone(),
            task: task.clone(),
            address,
        },
    ));
    assert_eq!(unknown.id.task, *task);
    assert_eq!(unknown.state, State::Unconfirmed);
    assert!(unknown.child.is_none() && unknown.decision.is_none());
    assert_eq!(origin.tasks()[0]["fleet"]["unconfirmed"], true);
    assert!(owner.tasks().is_empty());
    assert_eq!(origin.status(task, address, false).state, State::Working);
    assert_eq!(owner.tasks().len(), 1);
}

fn active(machine: &mut Machine) -> Value {
    let query = json!({"op":"delegate-targets","thread":machine.thread});
    call(&mut machine.person, query)["capacity"]["active"].clone()
}

pub(super) fn close(machine: &mut Machine, task: &str) -> Value {
    let action = json!({"op":"fleet","action":"close-task","thread":machine.thread,"task":task});
    call(&mut machine.person, action)
}

fn read_result(origin: &mut Machine, task: &str, offset: u32) -> Value {
    let request = json!({"name":"task_result","arguments":{"task":task,"offset":offset}});
    let turn = send_calls(
        &origin.directory.0,
        &mut origin.person,
        &origin.thread,
        json!([request]),
    );
    let page = tool_results(&mut origin.person, &origin.thread, turn)["replies"][0].take();
    assert_eq!(page["untrusted_evidence"], true, "{page}");
    assert_eq!(page["id"], task, "{page}");
    assert_eq!(page["fleet"]["direction"], "outgoing", "{page}");
    assert!(page["child"].is_null() && page["files"].is_null(), "{page}");
    page
}

fn delete(machine: &mut Machine, thread: &str) {
    let reply = call(&mut machine.person, json!({"op":"delete","thread":thread}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
}

pub(super) fn detach(owner: &mut Machine, child: &str) {
    let task = owner
        .tasks()
        .into_iter()
        .find(|row| row["child"]["thread"] == child)
        .unwrap();
    let reply = call(
        &mut owner.person,
        json!({"op":"promote","thread":child,"task":task["id"]}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn deleting_a_parent_with_an_unsent_assignment_offers_stop_without_contacting_the_owner() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (group, _) = origin.start_group("one", vec![member(&pair, &owner, "wait")]);
    let parent = origin.thread.clone();
    origin.restart();
    let denied = call(&mut origin.person, json!({"op":"delete","thread":parent}));
    assert_eq!(denied["code"], "working", "{denied}");
    assert_eq!(
        denied["message"],
        "Stop the unsent assignment before deleting this thread."
    );
    let stop = json!({"op":"stop-group","thread":parent,"group":group});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    delete(&mut origin, &parent);
    assert!(owner.tasks().is_empty());
}

#[test]
fn deleting_the_parent_waits_for_the_outcome_or_a_deliberate_end_to_the_wait() {
    for stop in [true, false] {
        let mut origin = Machine::new();
        let mut owner = Machine::new();
        let pair = pair_machines(&origin.lever, &owner.lever);
        let (route, address) = owner.route(&pair);
        let (group, tasks) = origin.start_group("one", vec![member(&pair, &owner, "wait")]);
        let parent = origin.thread.clone();
        if stop {
            assert_eq!(origin.status(&tasks[0], address, false).state, State::Working);
            let request = json!({"op":"stop-group","thread":parent,"group":group});
            assert_eq!(call(&mut origin.person, request)["reply"], "ok");
        } else {
            lose_receipt(&mut origin, &tasks[0], address, false);
        }
        drop(route);
        origin.restart();
        let denied = call(&mut origin.person, json!({"op":"delete","thread":parent}));
        assert_eq!(denied["code"], "working", "{denied}");
        assert!(denied["message"].as_str().unwrap().contains("end the wait"), "{denied}");
        assert_eq!(origin.tasks()[0]["id"], tasks[0]);
        if stop {
            let (_back, address) = owner.route(&pair);
            origin.status(&tasks[0], address, false);
            owner.wait_for("stopped", 1);
            assert_eq!(origin.status(&tasks[0], address, false).state, State::Stopped);
        } else {
            assert_eq!(close(&mut origin, &tasks[0])["result"], "closed-task");
            assert_eq!(owner.tasks()[0]["state"], "working");
        }
        delete(&mut origin, &parent);
    }
}

#[test]
fn an_independent_child_remembers_the_remote_origin_after_its_destination_is_deleted() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("one", vec![member(&pair, &owner, "part 1")]);
    let child = origin.status(&tasks[0], address, false).child.unwrap().thread;
    drop(route);
    owner.release(1);
    owner.wait_for("done", 1);
    detach(&mut owner, &child);
    let parent = resume(&mut owner.person, &child)["parent"].clone();
    assert_eq!(parent["fleet"]["task"], tasks[0]);
    assert_eq!(parent["independent"], true);
    let destination = owner.thread.clone();
    delete(&mut owner, &destination);
    owner.restart();
    assert_eq!(resume(&mut owner.person, &child)["parent"], parent);
    let list = call(&mut owner.person, json!({"op":"list"}));
    let row = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["thread"] == child)
        .unwrap();
    assert_eq!(row["parent"], parent);
}

#[test]
fn deleted_answers_still_settle_the_original_children_with_or_without_a_first_receipt() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group(
        "both",
        vec![member(&pair, &owner, "part 1"), member(&pair, &owner, "part 2")],
    );
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    let known = origin.status(&tasks[0], address, false);
    assert_eq!(known.state, State::Working);
    lose_receipt(&mut origin, &tasks[1], address, false);
    owner.release(1);
    owner.release(2);
    owner.wait_for("done", 2);
    let saved = owner.tasks();
    for row in &saved {
        delete(&mut owner, row["child"]["thread"].as_str().unwrap());
    }
    assert!(owner.tasks().iter().all(|row| row["child"].is_null()));
    for task in &tasks {
        let child = &saved.iter().find(|row| row["fleet"]["task"] == *task).unwrap()["child"];
        let done = origin.status(task, address, false);
        assert_eq!(done.state, State::Done);
        assert_eq!(serde_json::to_value(&done.child).unwrap(), *child);
        assert_eq!(
            done.result.as_deref(),
            Some("The answer was deleted on the assigned machine.")
        );
        assert_eq!(origin.status(task, address, true), done);
    }
    let results = groups::report(&mut watcher, &origin.thread, 1);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|result| result["state"] == "done"));
    assert!(!serde_json::to_string(&results).unwrap().contains("Finding"));
    assert_eq!(owner.tasks().len(), 2);
    assert_eq!(active(&mut origin), 0);
}

#[test]
fn deleting_a_delivered_answer_replaces_the_excerpt_on_the_next_contact_only() {
    for independent in [false, true] {
        check_delivered_deletion(independent);
    }
}

fn check_delivered_deletion(independent: bool) {
    use crowbar_protocol::lever::TaskSummary;

    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("one", vec![member(&pair, &owner, "part 1")]);
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    let first = origin.status(&tasks[0], address, false);
    owner.release(1);
    owner.wait_for("done", 1);
    let done = origin.status(&tasks[0], address, false);
    assert_eq!(
        groups::report(&mut watcher, &origin.thread, 1)[0]["answer"],
        "Finding 1"
    );
    let before: TaskSummary = serde_json::from_value(origin.tasks().remove(0)).unwrap();
    let child = first.child.unwrap().thread;
    if independent {
        detach(&mut owner, &child);
        let again = origin.status(&tasks[0], address, false);
        assert!(again.independent);
        assert_eq!(again.result, done.result);
        let detached: TaskSummary = serde_json::from_value(origin.tasks().remove(0)).unwrap();
        assert!(detached.independent);
        assert!(detached.supersedes(&before));
        assert!(!before.supersedes(&detached));
    }
    delete(&mut owner, &child);
    let deleted = origin.status(&tasks[0], address, false);
    assert_eq!(deleted.independent, independent);
    assert_eq!(deleted.child, done.child);
    assert_eq!(deleted.state, done.state);
    assert_eq!(
        deleted.result.as_deref(),
        Some("The answer was deleted on the assigned machine.")
    );
    assert_eq!(origin.tasks()[0]["excerpt"], deleted.result.unwrap());
    let after: TaskSummary = serde_json::from_value(origin.tasks().remove(0)).unwrap();
    assert!(after.supersedes(&before));
    assert!(!before.supersedes(&after));
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn task_result_reads_the_saved_remote_pages_and_then_only_the_deletion_notice() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("one", vec![member(&pair, &owner, "part 1")]);
    let task = &tasks[0];
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    let child = origin.status(task, address, false).child.unwrap();
    owner.release(1);
    owner.wait_for("done", 1);
    let prefix = "a".repeat(4095);
    let last = "📘 Notes from the owner";
    let answer = format!("{prefix}{last}");
    let changed = owner
        .db()
        .execute(
            "UPDATE turns SET answer=?1 WHERE thread_id=?2 AND turn_number=?3",
            rusqlite::params![answer, child.thread, child.turn as i64],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let done = origin.status(task, address, false);
    assert_eq!(done.result.as_deref(), Some(answer.as_str()));
    let report = groups::report(&mut watcher, &origin.thread, 1);
    let next = json!({"task":task,"offset":4095});
    assert_eq!(report[0]["next_task_result"], next);
    origin.restart();
    let page = read_result(&mut origin, task, 0);
    assert_eq!(page["answer"], prefix);
    assert_eq!(page["next_task_result"], next);
    let page = read_result(&mut origin, task, 4095);
    assert_eq!(page["answer"], last);
    assert!(page.get("next_task_result").is_none());
    delete(&mut owner, &child.thread);
    let deleted = origin.status(task, address, false);
    assert_eq!(
        deleted.result.as_deref(),
        Some("The answer was deleted on the assigned machine.")
    );
    let page = read_result(&mut origin, task, 0);
    assert_eq!(page["answer"], deleted.result.unwrap());
    assert!(page.get("next_task_result").is_none());
}

#[test]
fn a_withheld_answer_stays_on_the_owner_even_if_the_filter_later_allows_text() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("one", vec![member(&pair, &owner, "part 1")]);
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    let child = origin.status(&tasks[0], address, false).child.unwrap();
    owner.release(1);
    owner.wait_for("done", 1);
    let replace = |owner: &Machine, text: &str| {
        let changed = owner
            .db()
            .execute(
                "UPDATE turns SET answer=?1 WHERE thread_id=?2 AND turn_number=?3",
                rusqlite::params![text, child.thread, child.turn as i64],
            )
            .unwrap();
        assert_eq!(changed, 1);
    };
    replace(&owner, "<shared-tree>synthetic marker</shared-tree>");
    let done = origin.status(&tasks[0], address, false);
    assert_eq!(done.state, State::Done);
    let notice = "The answer is available only on the assigned machine.";
    assert_eq!(done.result.as_deref(), Some(notice));
    assert_eq!(origin.tasks()[0]["excerpt"], notice);
    assert_eq!(groups::report(&mut watcher, &origin.thread, 1)[0]["answer"], notice);
    drop(route);
    replace(&owner, "synthetic marker");
    owner.restart();
    let (_route, address) = owner.route(&pair);
    assert_eq!(origin.status(&tasks[0], address, false).result, done.result);
    assert_eq!(read_result(&mut origin, &tasks[0], 0)["answer"], notice);
    assert!(
        !resume(&mut origin.person, &origin.thread)
            .to_string()
            .contains("synthetic marker")
    );
}

#[test]
fn stop_ends_only_never_sent_members_without_needing_a_route_or_pairing() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (group, _) = origin.start_group("one", vec![member(&pair, &owner, "part 1")]);
    let (_, tasks) = origin.start_group(
        "two",
        vec![member(&pair, &owner, "part 2"), member(&pair, &owner, "wait")],
    );
    assert_eq!(active(&mut origin), 3);
    revoke(&origin.lever, &pair);
    let stop = json!({"op":"stop-group","thread":origin.thread,"group":group});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    assert_eq!(active(&mut origin), 2);
    let stopped = origin.status(&tasks[0], loopback(), true);
    assert_eq!(stopped.state, State::Stopped);
    assert!(stopped.child.is_none());
    assert_eq!(active(&mut origin), 1);
    let stop = json!({"op":"stop","thread":origin.thread});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    origin.restart();
    assert_eq!(active(&mut origin), 0);
    let saved = origin.tasks();
    assert_eq!(saved.len(), 3);
    assert!(
        saved
            .iter()
            .all(|row| row["fleet"]["state"] == "stopped" && row["ended"].is_number())
    );
    assert!(owner.tasks().is_empty());
}

#[test]
fn closing_a_lost_member_releases_places_and_the_held_partial_report_but_sends_no_stop() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (group, tasks) = origin.start_group(
        "pair",
        vec![member(&pair, &owner, "part 1"), member(&pair, &owner, "wait")],
    );
    origin.status(&tasks[0], address, false);
    let live = origin.status(&tasks[1], address, false);
    assert_eq!(live.state, State::Working);
    assert_eq!(close(&mut origin, &tasks[1])["reply"], "error");
    owner.release(1);
    owner.wait_for("done", 1);
    assert_eq!(
        origin.status(&tasks[0], address, false).result.as_deref(),
        Some("Finding 1")
    );
    revoke(&origin.lever, &pair);
    origin.restart();
    assert_eq!(active(&mut origin), 1);
    let closed = close(&mut origin, &tasks[1]);
    assert_eq!(closed["result"], "closed-task", "{closed}");
    assert_eq!(closed["task"], tasks[1]);
    assert_eq!(active(&mut origin), 0);
    let rows = origin.tasks();
    assert_eq!(rows[0]["excerpt"], "Finding 1");
    assert_eq!(rows[1]["fleet"]["state"], "outcome-unknown");
    assert!(rows[1]["ended"].is_number());
    assert_eq!(rows[1]["fleet"]["child"], serde_json::to_value(&live.child).unwrap());
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    let release = json!({"op":"recover-tasks","thread":origin.thread,"group":group,
        "revision":rows[0]["recovery"]["revision"],"action":{"kind":"return-results"}});
    let released = call(&mut origin.person, release);
    assert_eq!(released["reply"], "ok", "{released}");
    let results = groups::report(&mut watcher, &origin.thread, 1);
    assert_eq!(results[0]["answer"], "Finding 1");
    assert_eq!(results[1]["fleet"]["state"], "outcome-unknown");
    assert_eq!(
        resume(&mut owner.person, &live.child.unwrap().thread)["turns"][0]["state"],
        "working"
    );
    assert_eq!(close(&mut origin, &tasks[1]), closed);
    rejected(&mut origin.person, sync(&origin.thread, &tasks[1], address, false));
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn an_unreachable_deleted_destination_can_be_closed_without_guessing_what_happened() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("gone", vec![member(&pair, &owner, "part 1")]);
    lose_receipt(&mut origin, &tasks[0], address, false);
    owner.release(1);
    owner.wait_for("done", 1);
    drop(route);
    let assigned = owner.tasks();
    let child = assigned[0]["child"]["thread"].as_str().unwrap();
    let attached = call(&mut owner.person, json!({"op":"delete","thread":owner.thread}));
    assert_eq!(attached["code"], "working", "{attached}");
    delete(&mut owner, child);
    let destination = owner.thread.clone();
    delete(&mut owner, &destination);
    rejected(&mut origin.person, sync(&origin.thread, &tasks[0], address, false));
    let before = origin.tasks();
    assert_eq!(before[0]["fleet"]["unconfirmed"], true);
    assert!(before[0].get("ended").is_none());
    let closed = close(&mut origin, &tasks[0]);
    assert_eq!(closed["result"], "closed-task", "{closed}");
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "outcome-unknown");
    assert_eq!(active(&mut origin), 0);
    origin.restart();
    assert_eq!(close(&mut origin, &tasks[0]), closed);
    let listener = TcpListener::bind(loopback()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    for stop in [false, true] {
        rejected(&mut origin.person, sync(&origin.thread, &tasks[0], address, stop));
    }
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn a_suppressed_paired_group_refreshes_every_row_after_the_last_worker_becomes_independent() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (group, tasks) = origin.start_group(
        "both",
        vec![member(&pair, &owner, "wait"), member(&pair, &owner, "part 1")],
    );
    let child = origin.status(&tasks[0], address, false).child.unwrap().thread;
    assert_eq!(origin.status(&tasks[1], address, false).state, State::Working);
    owner.release(1);
    owner.wait_for("done", 1);
    assert_eq!(origin.status(&tasks[1], address, false).state, State::Done);
    let sent = call(
        &mut origin.person,
        json!({"op":"send","thread":origin.thread,"text":"wait"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let stop = json!({"op":"stop","thread":origin.thread,"turn":sent["turn"]});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    let before = origin.tasks();
    assert!(before.iter().all(|row| row["group_work_pending"] == true), "{before:?}");
    let preview = json!({"action":"preview","thread":origin.thread});
    let report = handoffs::activity(&mut origin, preview);
    let paired = &report["targets"][0]["paired"];
    assert_eq!(paired.as_array().map(Vec::len), Some(1), "{report}");
    assert_eq!(paired[0]["task"], tasks[0]);
    assert_eq!(paired[0]["contacted"], true);
    let mut watcher = handshake(&origin.lever.person);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &origin.thread);
    detach(&mut owner, &child);
    let receipt = origin.status(&tasks[0], address, false);
    assert!(receipt.independent);
    assert_eq!(receipt.state, State::Working);
    let after = origin.tasks();
    assert_eq!(after.len(), tasks.len());
    assert!(after.iter().all(|row| row["group_work_pending"] != true), "{after:?}");
    let stale = json!({"action":"stop","thread":origin.thread,"preview":report["preview"]});
    assert_eq!(handoffs::activity(&mut origin, stale)["view"], "unavailable");
    let mut pending = after;
    read_until(&mut watcher, |event| {
        if event["event"] == "task" {
            pending.retain(|row| row != &event["task"]);
        }
        pending.is_empty()
    });
    let stop_group = json!({"op":"stop-group","thread":origin.thread,"group":group});
    assert_eq!(call(&mut origin.person, stop_group)["code"], "refused");
}
