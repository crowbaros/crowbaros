mod proposals;

use super::*;

#[test]
fn checking_an_uncertain_assignment_cannot_start_it_when_another_client_restores_the_link() {
    let mut work = Linked::new();
    let task = work.assign("check", "wait");
    let mut drawer = handshake(&work.origin.lever.surface);
    let (_route, address) = work.owner.route(&work.pair);
    let check = json!({"op":"linked-project","action":"goal-task","operation":{
        "kind":"status","thread":work.origin.thread,"task":task,"address":address
    }});
    assert_eq!(call(&mut drawer, check.clone())["reply"], "error");
    assert_eq!(work.paired(&task)["view"]["unconfirmed"], false);
    assert!(work.owner.tasks().is_empty());
    lifecycle::miss_contact(&mut work.origin, &task);
    let directory = work.origin.directory.0.clone();
    let terminal = crate::codex::promotion::terminal(&directory, &work.origin.lever);
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    let receipt = format!("fleet receipt {} {task} IP:PORT", work.origin.thread);
    let sync = format!("fleet sync {} {task} IP:PORT", work.origin.thread);
    assert!(
        ok && status.contains(&receipt) && status.contains(&sync) && status.contains("may start"),
        "{status}"
    );
    let unlinked = call(
        &mut work.origin.person,
        json!({"op":"linked-project","action":"unlink","link":work.link}),
    );
    assert_eq!(unlinked["result"], "unlinked", "{unlinked}");
    assert_eq!(work.paired(&task)["unlinked"], true);
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(
        ok && status.contains("fleet receipt") && !status.contains("fleet sync"),
        "{status}"
    );
    let (_share, destination) = projects::share(
        &work.owner.lever,
        &work.pair.reversed(),
        work.link["place"]["project"].as_str().unwrap(),
    );
    let relinked = call(
        &mut work.origin.person,
        json!({
            "op":"linked-project","action":"link","local":work.read["project"],
            "destination":destination,"place":work.link["place"]
        }),
    );
    assert_eq!(relinked["result"], "linked", "{relinked}");
    assert!(work.paired(&task).get("unlinked").is_none());
    let reply = call(&mut drawer, check);
    assert_eq!(reply["response"]["state"], "unconfirmed", "{reply}");
    assert!(work.owner.tasks().is_empty());
    let (ok, status) = terminal(
        &["fleet", "receipt", &work.origin.thread, &task, &address.to_string()],
        "",
    );
    assert!(!ok && status.contains("Awaiting confirmation"), "{status}");
    assert!(work.owner.tasks().is_empty());
    assert_eq!(work.sync(&task, address)["response"]["state"], "working");
    assert_eq!(work.owner.tasks().len(), 1);
}

fn independent_receipt(done: bool) {
    let mut work = Linked::new();
    let (route, address) = work.owner.route(&work.pair);
    let task = work.assign("check", if done { "Check assigned folder" } else { "wait" });
    let child = work.origin.status(&task, address, false).child.unwrap().thread;
    if done {
        work.owner.wait_for("done", 1);
        assert_eq!(work.sync(&task, address)["response"]["check"], "finished");
    }
    drop(route);
    if !done {
        stop_goal(&mut work.origin, &work.stop);
        assert_eq!(work.paired(&task)["view"]["state"], "stopping");
    }
    lifecycle::detach(&mut work.owner, &child);
    let (_route, address) = work.owner.route(&work.pair);
    let updated = work.sync(&task, address);
    let state = if done { "done" } else { "working" };
    assert_eq!(updated["response"]["independent"], true, "{updated}");
    assert_eq!(updated["response"]["state"], state, "{updated}");
    let page = call(&mut work.origin.person, work.read.clone());
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    assert!(page["goals"][0].get("pending_stops").is_none(), "{page}");
    let row = &page["status"][goal]["tasks"][0];
    assert_eq!(row["id"], task, "{page}");
    let paired = &row["paired"];
    assert_eq!(paired["view"]["child"]["thread"], child);
    assert_eq!(paired["view"]["independent"], true);
    assert_eq!(paired["view"]["state"], state);
    if done {
        assert_eq!(paired["view"]["check"], "finished");
        assert_eq!(paired["excerpt"], "Read the findings");
    } else {
        assert_eq!(page["goals"][0]["state"], "stopped");
        assert_eq!(resume(&mut work.owner.person, &child)["turns"][0]["state"], "working");
    }
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(ok, "{status}");
    for expected in [&task, &child, &work.pair.peer.id.0] {
        assert!(status.contains(expected), "{status}");
    }
    assert!(status.to_lowercase().contains("independent"), "{status}");
    if !done {
        let (ok, tasks) = terminal(&["tasks", &work.origin.thread], "");
        assert!(ok && tasks.contains("fleet receipt"), "{tasks}");
        assert!(
            !tasks.contains("fleet sync") && !tasks.contains("fleet stop"),
            "{tasks}"
        );
    }
    for stale in ["Stop unconfirmed", "stop-group", "fleet sync", "fleet decide"] {
        assert!(!status.contains(stale), "{status}");
    }
    if done {
        assert!(
            status.contains("Read the findings") && status.contains("Test command finished"),
            "{status}"
        );
    }
}

#[test]
fn promoting_during_an_offline_goal_stop_keeps_the_independent_child_on_the_receipt() {
    independent_receipt(false);
}

#[test]
fn promoting_after_completion_keeps_the_answer_and_verification_on_the_receipt() {
    independent_receipt(true);
}

fn shared_source(declined: bool) {
    let mut work = Linked::new();
    let thread = work.origin.thread.clone();
    let person = &mut work.origin.person;
    let mode = if declined {
        let changed = call(person, json!({"op":"set-mode","thread":thread,"mode":"read-only"}));
        assert_eq!(changed["reply"], "mode-set", "{changed}");
        "read-only"
    } else {
        "unrestricted"
    };
    let text = if declined { "run" } else { "wait" };
    let sent = call(
        person,
        json!({
            "op":"send","thread":thread,"conversation":work.read["project"],"draft_key":"third",
            "expected_mode":mode,"workspace":{"type":"root","folder":work.origin.directory.0.join("Book")},
            "text":text,"goal":{"goal":work.stop["change"]["goal"],"expected_revision":1}
        }),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    if declined {
        let approval = waiting(person);
        let mut drawer = handshake(&work.origin.lever.surface);
        let decline = json!({"op":"answer","thread":thread,"request":approval["request"],"answer":"no"});
        assert_eq!(call(&mut drawer, decline)["reply"], "ok");
        assert_eq!(text_of(&turn_events(person, &thread, 3)), "decline");
    } else {
        read_until(person, |event| event["event"] == "text" && event["turn"] == 3);
    }
    let second = call(
        person,
        json!({
            "op":"change-goal","version":1,"project":work.read["project"],"thread":thread,
            "key":format!("{:032x}",3),"change":{"kind":"add","turn":3,"text":"Check the second edition"}
        }),
    );
    assert_eq!(second["reply"], "goal-changed", "{second}");
    let goal = second["goal"]["goal"].as_str().unwrap();
    let mut request = work.request("second", "part 1");
    request["operation"]["turn"] = json!(3);
    request["operation"]["assignment"]["goal"]["goal"] = json!(goal);
    let saved = call(&mut work.origin.person, request);
    assert_eq!(saved["result"], "assigned", "{saved}");
    let task = saved["tasks"][0].as_str().unwrap();
    let group = saved["group"].as_str().unwrap();
    let (_route, address) = work.owner.route(&work.pair);
    let started = work.sync(task, address);
    assert_eq!(started["response"]["state"], "working", "{started}");
    if !declined {
        stop_goal(&mut work.origin, &work.stop);
        wait_until("the first goal to stop", || {
            resume(&mut work.origin.person, &thread)["turns"][2]["state"] == "stopped"
        });
    }
    returned(&work, task, group, address, goal, 3);
}

fn returned(work: &Linked, task: &str, group: &str, address: SocketAddr, goal: &str, after: u64) {
    let thread = work.origin.thread.clone();
    let mut watcher = handshake(&work.origin.lever.person);
    resume(&mut watcher, &thread);
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    assert_eq!(work.sync(task, address)["response"]["state"], "done");
    let db = work.origin.db();
    let state = || {
        db.query_row(
        "SELECT g.delivery,w.held,g.return_turn FROM task_groups g JOIN goal_wakes w ON w.group_id=g.id WHERE g.id=?1",
        [group],
        |row| Ok((row.get::<_, String>(0)?,row.get::<_, Option<String>>(1)?,row.get::<_, Option<i64>>(2)?)),
    ).unwrap()
    };
    wait_until("result delivery or a hold", || {
        matches!(state().0.as_str(), "held" | "delivered" | "suppressed")
    });
    assert_eq!(state(), ("delivered".to_owned(), None, Some(after as i64 + 1)));
    assert_eq!(groups::report(&mut watcher, &thread, after)[0]["answer"], "Finding 1");
    let recipient: String = db
        .query_row(
            "SELECT goal FROM goal_turns WHERE thread=?1 AND turn=?2",
            rusqlite::params![thread, after as i64 + 1],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(recipient, goal);
}

#[test]
fn a_declined_request_for_another_goal_cannot_hold_the_linked_result() {
    shared_source(true);
}

#[test]
fn stopping_another_goal_on_the_source_turn_cannot_hold_the_linked_result() {
    shared_source(false);
}

#[test]
fn the_person_can_collect_an_independent_childs_original_result_without_controlling_it() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("check", "part 1");
    let child = work.origin.status(&task, address, false).child.unwrap().thread;
    lifecycle::detach(&mut work.owner, &child);
    let updated = work.sync(&task, address);
    assert_eq!(updated["response"]["independent"], true, "{updated}");
    let page = call(&mut work.origin.person, work.read.clone());
    assert_eq!(page["goals"][0]["scope"]["groups"], 1, "{page}");
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(ok && status.contains("fleet receipt"), "{status}");
    assert!(
        !status.contains("fleet sync") && !status.contains("stop-group"),
        "{status}"
    );
    let mut watcher = handshake(&work.origin.lever.person);
    resume(&mut watcher, &work.origin.thread);
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    let (ok, status) = terminal(
        &["fleet", "receipt", &work.origin.thread, &task, &address.to_string()],
        "",
    );
    assert!(
        ok && status.contains("independent") && status.contains("Finding 1"),
        "{status}"
    );
    assert_eq!(
        groups::report(&mut watcher, &work.origin.thread, 2)[0]["answer"],
        "Finding 1"
    );
    let page = call(&mut work.origin.person, work.read.clone());
    assert!(page["goals"][0].get("scope").is_none(), "{page}");
    assert_eq!(
        page["status"][work.stop["change"]["goal"].as_str().unwrap()]["tasks"][0]["paired"]["excerpt"],
        "Finding 1"
    );
}

fn assign_and_receive(mut work: Linked, after: u64) {
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("second", "part 1");
    let started = work.sync(&task, address);
    assert_eq!(started["response"]["state"], "working", "{started}");
    let group = started["response"]["id"]["group"].as_str().unwrap();
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    returned(&work, &task, group, address, goal, after);
    let page = call(&mut work.origin.person, work.read);
    assert!(page["goals"][0].get("scope").is_none(), "{page}");
}

#[test]
fn an_ordinary_message_with_a_declined_request_can_become_a_goal_and_receive_a_linked_result() {
    let work = Linked::from_conversation(|origin| {
        let project = first_message(origin, "read-only", "run");
        let approval = waiting(&mut origin.person);
        let mut drawer = handshake(&origin.lever.surface);
        let decline = json!({"op":"answer","thread":origin.thread,"request":approval["request"],"answer":"no"});
        assert_eq!(call(&mut drawer, decline)["reply"], "ok");
        assert_eq!(text_of(&turn_events(&mut origin.person, &origin.thread, 1)), "decline");
        first_goal(origin, &project)
    });
    assign_and_receive(work, 1);
}

#[test]
fn a_failed_ordinary_message_with_a_recorded_prompt_can_become_a_goal_and_receive_a_linked_result() {
    let work = Linked::from_conversation(|origin| {
        let project = first_message(origin, "read-only", "Provider unavailable for this handoff");
        let events = turn_events(&mut origin.person, &origin.thread, 1);
        assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
        let recorded = origin
            .db()
            .execute(
                "UPDATE turns SET prompted=1 WHERE thread_id=?1 AND turn_number=1 AND state='failed'",
                [&origin.thread],
            )
            .unwrap();
        assert_eq!(recorded, 1);
        first_goal(origin, &project)
    });
    assign_and_receive(work, 1);
}

#[test]
fn a_stopped_ordinary_message_can_receive_a_linked_result_only_after_the_person_resumes() {
    let mut work = Linked::from_conversation(|origin| {
        let project = first_message(origin, "unrestricted", "wait");
        read_until(&mut origin.person, |event| {
            event["event"] == "text" && event["turn"] == 1
        });
        let mut drawer = handshake(&origin.lever.surface);
        assert_eq!(
            call(&mut drawer, json!({"op":"stop","thread":origin.thread}))["reply"],
            "ok"
        );
        let events = turn_events(&mut origin.person, &origin.thread, 1);
        assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
        first_goal(origin, &project)
    });
    let blocked = work.request("blocked", "part 1");
    let reply = call(&mut work.origin.person, blocked);
    assert_eq!(reply["reply"], "error", "{reply}");
    assert!(work.origin.tasks().is_empty());
    message_goal(&mut work.origin, &work.read, &work.stop);
    assign_and_receive(work, 2);
}

#[test]
fn an_independent_childs_pending_result_stays_ahead_of_eight_newer_completed_receipts() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("pending", "part 1");
    let child = work.origin.status(&task, address, false).child.unwrap().thread;
    lifecycle::detach(&mut work.owner, &child);
    assert_eq!(work.sync(&task, address)["response"]["independent"], true);
    let mut watcher = handshake(&work.origin.lever.person);
    resume(&mut watcher, &work.origin.thread);
    for n in 1..=8 {
        let recent = work.assign(&format!("recent-{n}"), "Check assigned folder");
        work.sync(&recent, address);
        work.owner.wait_for("done", n);
        assert_eq!(work.sync(&recent, address)["response"]["state"], "done");
        assert_eq!(
            groups::report(&mut watcher, &work.origin.thread, n as u64 + 1)[0]["answer"],
            "Read the findings"
        );
    }
    let mut drawer = handshake(&work.origin.lever.surface);
    let page = call(&mut drawer, work.read.clone());
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    let status = &page["status"][goal];
    assert_eq!(page["goals"][0]["scope"]["groups"], 1, "{page}");
    assert_eq!(status["more_tasks"], true);
    assert_eq!(status["tasks"].as_array().unwrap().len(), 8);
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, printed) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    let command = format!("fleet receipt {} {task} IP:PORT", work.origin.thread);
    assert_eq!(
        (status["tasks"][0]["id"].as_str(), ok && printed.contains(&command)),
        (Some(task.as_str()), true)
    );
    assert_eq!(status["tasks"][0]["paired"]["view"]["independent"], true);
    work.owner.release(1);
    work.owner.wait_for("done", 9);
    let (ok, result) = terminal(
        &["fleet", "receipt", &work.origin.thread, &task, &address.to_string()],
        "",
    );
    assert!(ok && result.contains("Finding 1"), "{result}");
    assert_eq!(
        groups::report(&mut watcher, &work.origin.thread, 10)[0]["answer"],
        "Finding 1"
    );
    let page = call(&mut drawer, work.read);
    assert!(page["goals"][0].get("scope").is_none(), "{page}");
}

fn own_message(text: &str) -> Linked {
    let mut work = Linked::from_conversation(|origin| {
        let project = first_message(origin, "read-only", "Check references");
        assert_eq!(text_of(&turn_events(&mut origin.person, &origin.thread, 1)), "answered");
        first_goal(origin, &project)
    });
    let sent = call(
        &mut work.origin.person,
        json!({
            "op":"send","thread":work.origin.thread,"conversation":work.read["project"],"draft_key":"second",
            "expected_mode":"read-only","workspace":{"type":"root","folder":work.origin.directory.0.join("Book")},
            "text":text,"goal":{"goal":work.stop["change"]["goal"],"expected_revision":1}
        }),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    work
}

fn decline_own_request(work: &mut Linked, approval: &Value) {
    let mut drawer = handshake(&work.origin.lever.surface);
    let decline = json!({"op":"answer","thread":work.origin.thread,"request":approval["request"],"answer":"no"});
    assert_eq!(call(&mut drawer, decline)["reply"], "ok");
    assert_eq!(
        text_of(&turn_events(&mut work.origin.person, &work.origin.thread, 2)),
        "decline"
    );
}

#[test]
fn an_earlier_decline_on_this_goal_cannot_hold_a_new_linked_assignment() {
    let mut work = own_message("run");
    let approval = waiting(&mut work.origin.person);
    decline_own_request(&mut work, &approval);
    assign_and_receive(work, 2);
}

#[test]
fn an_earlier_failed_prompt_on_this_goal_cannot_hold_a_new_linked_assignment() {
    let mut work = own_message("Provider unavailable for this handoff");
    let events = turn_events(&mut work.origin.person, &work.origin.thread, 2);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    let prompted: bool = work
        .origin
        .db()
        .query_row(
            "SELECT prompted FROM turns WHERE thread_id=?1 AND turn_number=2",
            [&work.origin.thread],
            |r| r.get(0),
        )
        .unwrap();
    assert!(prompted);
    assign_and_receive(work, 2);
}

#[test]
fn an_earlier_stop_on_this_goal_cannot_hold_a_new_linked_assignment_after_resume() {
    let mut work = own_message("wait");
    read_until(&mut work.origin.person, |event| {
        event["event"] == "text" && event["turn"] == 2
    });
    stop_goal(&mut work.origin, &work.stop);
    wait_until("the goal to stop", || {
        resume(&mut work.origin.person, &work.origin.thread)["turns"][1]["state"] == "stopped"
    });
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    let resumed = call(
        &mut work.origin.person,
        json!({"op":"change-goal","version":1,"project":work.read["project"],"thread":work.origin.thread,
            "key":format!("{:032x}",3),"change":{"kind":"resume","goal":goal,"expected_revision":2}}),
    );
    assert_eq!(resumed["goal"]["revision"], 3, "{resumed}");
    let mut request = work.request("resumed", "part 1");
    request["operation"]["assignment"]["goal"]["revision"] = json!(3);
    let saved = call(&mut work.origin.person, request);
    assert_eq!(saved["result"], "assigned", "{saved}");
    let task = saved["tasks"][0].as_str().unwrap();
    let group = saved["group"].as_str().unwrap();
    let (_route, address) = work.owner.route(&work.pair);
    assert_eq!(work.sync(task, address)["response"]["state"], "working");
    returned(&work, task, group, address, goal, 2);
}

#[test]
fn a_request_still_waiting_at_assignment_holds_the_report_when_declined_even_after_retry_and_restart() {
    let mut work = own_message("run");
    let approval = waiting(&mut work.origin.person);
    let task = work.assign("read", "part 1");
    decline_own_request(&mut work, &approval);
    work.origin.restart();
    held_after_retry(work, task, 2);
}

#[test]
fn declining_a_helpers_request_after_assignment_holds_the_report_even_when_its_turn_ended_first() {
    let mut work = own_message("decline helper");
    let events = turn_events(&mut work.origin.person, &work.origin.thread, 2);
    assert_eq!(text_of(&events), "parent complete");
    let request = events
        .iter()
        .find(|event| event["event"] == "request" && event["state"] == "waiting")
        .unwrap();
    assert!(request["subagent"].is_string());
    let task = work.assign("read", "part 1");
    let mut drawer = handshake(&work.origin.lever.surface);
    let decline = json!({"op":"answer","thread":work.origin.thread,"request":request["request"],"answer":"no"});
    assert_eq!(call(&mut drawer, decline)["reply"], "ok");
    read_until(&mut work.origin.person, |event| {
        event["event"] == "subagent" && event["state"] == "done"
    });
    held_after_retry(work, task, 2);
}

fn held_after_retry(mut work: Linked, task: String, turns: usize) {
    assert_eq!(work.assign("read", "part 1"), task);
    let (_route, address) = work.owner.route(&work.pair);
    assert_eq!(work.sync(&task, address)["response"]["state"], "working");
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    assert_eq!(work.sync(&task, address)["response"]["state"], "done");
    let db = work.origin.db();
    let delivery = || {
        db.query_row(
            "SELECT g.delivery,g.return_turn FROM task_groups g JOIN tasks a ON a.group_id=g.id WHERE a.id=?1",
            [&task],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .unwrap()
    };
    wait_until("the held or delivered report", || {
        matches!(delivery().0.as_str(), "held" | "delivered")
    });
    assert_eq!(delivery(), ("held".into(), None));
    let row = task_on_goal(&mut work.origin, &work.read, &task);
    assert_eq!(row["paired"]["excerpt"], "Finding 1");
    assert!(
        row["waiting"]
            .as_str()
            .is_some_and(|reason| reason.contains("You declined a request.")),
        "{row}"
    );
    assert_eq!(
        resume(&mut work.origin.person, &work.origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        turns
    );
}

#[test]
fn eight_pending_independent_results_cannot_hide_an_attached_send_or_retry() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let saved = work.assign("saved", "wait");
    let unknown = work.assign("unconfirmed", "wait");
    lifecycle::miss_contact(&mut work.origin, &unknown);
    for n in 1..=8 {
        let recent = work.assign(&format!("recent-{n}"), "wait");
        let child = work.origin.status(&recent, address, false).child.unwrap().thread;
        lifecycle::detach(&mut work.owner, &child);
        let receipt = work.sync(&recent, address);
        assert_eq!(receipt["response"]["independent"], true, "{receipt}");
        assert_eq!(receipt["response"]["state"], "working", "{receipt}");
    }
    let parent = &work.origin.thread;
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, tasks) = terminal(&["tasks", parent], "");
    assert!(ok, "{tasks}");
    let send = format!("fleet sync {parent} {saved} IP:PORT");
    let receipt = format!("fleet receipt {parent} {unknown} IP:PORT");
    let retry = format!("fleet sync {parent} {unknown} IP:PORT");
    let (ok, project) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(ok, "{project}");
    let guidance = [&tasks, &project].map(|text| {
        let offered = (text.find(&receipt), text.find("may start"), text.find(&retry));
        (
            text.contains(&send),
            matches!(offered, (Some(c), Some(w), Some(s)) if c < w && w < s),
        )
    });
    let mut drawer = handshake(&work.origin.lever.surface);
    let page = call(&mut drawer, work.read);
    let status = &page["status"][work.stop["change"]["goal"].as_str().unwrap()];
    assert_eq!(status["more_tasks"], true);
    let rows = status["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    let visible = [saved, unknown].map(|task| rows.iter().any(|row| row["id"] == task));
    assert_eq!((guidance, visible), ([(true, true); 2], [true; 2]));
    assert_eq!(work.owner.tasks().len(), 8);
}
