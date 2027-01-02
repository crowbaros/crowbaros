use super::*;
use crowbar_protocol::lever::FleetTaskId;

#[test]
fn a_handoff_reconnects_without_taking_over_the_linked_goals_stop_on_the_same_route() {
    let mut work = Linked::new();
    let (listener, address) = work.owner.route(&work.pair);
    let control = handoffs::open(&work.origin, &work.owner, &work.pair, address);
    let (_, replies) = handoffs::approve(&mut work.origin, &work.owner, &work.pair, "part 1");
    let handoff = &replies[0]["tasks"][0];
    assert_eq!(handoff["fleet"]["handoff"], true, "{replies}");
    assert!(handoff["fleet"].get("goal").is_none());
    let handoff_id = handoff["task"].as_str().unwrap();
    assert_eq!(work.sync(handoff_id, address)["reply"], "error");
    let task = work.assign("linked", "wait");
    let started = work.sync(&task, address);
    assert_eq!(started["response"]["state"], "working", "{started}");
    let linked = &started["response"]["child"];
    assert_ne!(handoff["fleet"]["child"], *linked);
    assert_eq!(work.owner.tasks().len(), 2);
    drop(control);
    drop(listener);
    stop_goal(&mut work.origin, &work.stop);
    assert_eq!(work.paired(&task)["view"]["state"], "stopping");
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    work.origin.restart();
    let (_listener, address) = work.owner.route(&work.pair);
    let _control = handoffs::open(&work.origin, &work.owner, &work.pair, address);
    work.origin.wait_for("done", 1);
    let tasks = work.origin.tasks();
    let received = tasks.iter().find(|row| row["id"] == handoff_id).unwrap();
    assert_eq!(received["excerpt"], "Finding 1");
    assert_eq!(received["fleet"]["child"], handoff["fleet"]["child"]);
    assert_eq!(work.paired(&task)["view"]["state"], "stopping");
    assert!(
        work.owner
            .tasks()
            .iter()
            .any(|row| row["child"]["thread"] == linked["thread"] && row["state"] == "working")
    );
    work.sync(&task, address);
    work.owner.wait_for("stopped", 1);
    let stopped = work.sync(&task, address);
    assert_eq!(stopped["response"]["state"], "stopped");
    assert_eq!(stopped["response"]["child"], *linked);
    assert_eq!(stopped["response"]["id"], started["response"]["id"]);
    assert_eq!(work.owner.tasks().len(), 2);
}

#[test]
fn a_new_goal_from_a_scoped_message_can_send_work_before_and_after_the_messages_goal_stops() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let second = call(
        &mut work.origin.person,
        json!({
            "op":"change-goal","version":1,"project":work.read["project"],"thread":work.origin.thread,
            "key":format!("{:032x}",3),"change":{"kind":"add","turn":2,"text":"Check the second edition"}
        }),
    );
    assert_eq!(second["reply"], "goal-changed", "{second}");
    let goal = second["goal"]["goal"].as_str().unwrap();
    let original = work.stop["change"]["goal"].as_str().unwrap();
    let mut assigned = Vec::new();
    for key in ["before", "after"] {
        let mut request = work.request(key, "wait");
        request["operation"]["turn"] = json!(2);
        request["operation"]["assignment"]["goal"]["goal"] = json!(goal);
        let saved = call(&mut work.origin.person, request);
        assert_eq!(saved["result"], "assigned", "{saved}");
        let task = saved["tasks"][0].as_str().unwrap();
        let receipt = work.sync(task, address);
        assert_eq!(receipt["response"]["state"], "working", "{receipt}");
        assigned.push(task.to_owned());
        if key == "before" {
            stop_goal(&mut work.origin, &work.stop);
        }
        let page = call(&mut work.origin.person, work.read.clone());
        assert!(page["status"][original]["tasks"].as_array().is_none_or(Vec::is_empty));
        let tasks = page["status"][goal]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), assigned.len());
        for id in &assigned {
            assert!(
                tasks
                    .iter()
                    .any(|row| row["id"] == *id && row["paired"]["view"]["state"] == "working")
            );
        }
    }
    let mut stop = work.stop.clone();
    stop["key"] = json!(format!("{:032x}", 4));
    stop["change"]["goal"] = json!(goal);
    stop_goal(&mut work.origin, &stop);
    for task in &assigned {
        work.sync(task, address);
    }
    work.owner.wait_for("stopped", 2);
}

fn unconfirmed(unlink: bool) {
    let mut work = Linked::new();
    let task = work.assign("check", "wait");
    lifecycle::miss_contact(&mut work.origin, &task);
    if unlink {
        let reply = call(
            &mut work.origin.person,
            json!({"op":"linked-project","action":"unlink","link":work.link}),
        );
        assert_eq!(reply["result"], "unlinked", "{reply}");
    } else {
        let edited = call(
            &mut work.origin.person,
            json!({
                "op":"change-goal","version":1,"project":work.read["project"],"thread":work.origin.thread,
                "key":format!("{:032x}",3),"change":{"kind":"edit","goal":work.stop["change"]["goal"],
                "expected_revision":1,"text":"Only the second edition"}
            }),
        );
        assert_eq!(edited["goal"]["revision"], 2, "{edited}");
    }
    let (_route, address) = work.owner.route(&work.pair);
    let unknown = work.sync(&task, address);
    assert_eq!(unknown["response"]["state"], "unconfirmed", "{unknown}");
    assert!(work.owner.tasks().is_empty());
    let row = task_on_goal(&mut work.origin, &work.read, &task);
    let group = row["group"].as_str().unwrap();
    let parent = work.origin.thread.clone();
    let directory = work.origin.directory.0.clone();
    let terminal = crate::codex::promotion::terminal(&directory, &work.origin.lever);
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(
        ok && status.contains(&format!("crowbar-agent stop-group {parent} {group}")),
        "{status}"
    );
    let (ok, tasks) = terminal(&["tasks", &parent], "");
    assert!(
        ok && tasks.contains(&format!("fleet receipt {parent} {task} IP:PORT")),
        "{tasks}"
    );
    assert!(!tasks.contains("fleet sync"), "{tasks}");
    assert!(tasks.contains("Only the assigned machine can confirm Stop"), "{tasks}");
    let (ok, report) = terminal(&["stop-group", &parent, group], "");
    assert!(ok, "{report}");
    assert_eq!(work.sync(&task, address)["response"]["state"], "stopped");
    assert!(work.owner.tasks().is_empty());
}

#[test]
fn after_an_edit_the_person_can_end_an_unconfirmed_assignment_that_never_arrived() {
    unconfirmed(false);
}

#[test]
fn after_unlinking_the_person_can_end_an_unconfirmed_assignment_that_never_arrived() {
    unconfirmed(true);
}

#[test]
fn repeating_a_terminal_assignment_after_it_took_the_last_place_recovers_the_same_member() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let offer = call(&mut work.origin.person, targets(&work.link, address));
    let room = offer["response"]["capacity"]["available"].as_u64().unwrap();
    assert!((1..=3).contains(&room));
    for n in 1..room {
        let task = work.assign(&format!("other-{n}"), "wait");
        assert_eq!(work.sync(&task, address)["response"]["state"], "working");
    }
    let directory = work.origin.directory.0.clone();
    let terminal = crate::codex::promotion::terminal(&directory, &work.origin.lever);
    let address_text = address.to_string();
    let args = [
        "fleet",
        "assign-goal",
        work.read["project"].as_str().unwrap(),
        &work.pair.peer.id.0,
        &address_text,
        offer["response"]["linked"]["id"].as_str().unwrap(),
        work.stop["change"]["goal"].as_str().unwrap(),
        "1",
        "last",
        "fixture",
        "fixture",
        "high",
        "commands",
        "wait",
    ];
    let (ok, first) = terminal(&args, "");
    assert!(ok, "{first}");
    let task = first
        .lines()
        .find_map(|line| line.strip_prefix("Task "))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let filled = call(&mut work.origin.person, targets(&work.link, address));
    assert_eq!(filled["response"]["capacity"]["available"], 0);
    let (ok, second) = terminal(&args, "");
    assert!(
        ok && second.contains(task) && !second.contains("Nothing sent"),
        "{second}"
    );
    assert_eq!(work.owner.tasks().len(), room as usize);
    assert_eq!(work.origin.tasks().len(), room as usize);
}

#[test]
fn a_brief_that_is_too_large_is_distinct_from_a_private_brief() {
    let mut work = Linked::new();
    let big = work.request("big", &"a".repeat(50 * 1024));
    let reply = call(&mut work.origin.person, big);
    assert_eq!(reply["reply"], "error");
    let message = reply["message"].as_str().unwrap();
    assert!(
        message.contains("brief") && message.contains("KiB") && !message.contains("private"),
        "{message}"
    );
    assert!(work.origin.tasks().is_empty() && work.owner.tasks().is_empty());
}

fn sized_start(work: &Linked, task: &str, bytes: usize) -> FleetTaskCall {
    let binding: String = work
        .origin
        .db()
        .query_row("SELECT binding FROM fleet_outbox WHERE task=?1", [task], |r| r.get(0))
        .unwrap();
    let id: FleetTaskId = serde_json::from_str(&binding).unwrap();
    let call_for = |brief: &str| FleetTaskCall::Start {
        id: id.clone(),
        work: member(&work.pair, &work.owner, brief).work,
    };
    let size = |call: &FleetTaskCall| {
        serde_json::to_vec(&FleetCall::Task(Box::new(call.clone())))
            .unwrap()
            .len()
    };
    let len = bytes - size(&call_for(""));
    let brief = format!("{}{}", r#"""#.repeat(len / 2), "a".repeat(len % 2));
    let start = call_for(&brief);
    assert!(serde_json::to_vec(&start).unwrap().len() <= 40 * 1024);
    assert_eq!(size(&start), bytes);
    start
}

#[test]
fn refusing_an_oversized_saved_operation_leaves_it_unsent_and_locally_stoppable() {
    let mut work = Linked::new();
    let task = work.assign("read", "wait");
    let FleetTaskCall::Start { work: oversized, .. } = sized_start(&work, &task, 40 * 1024 + 1) else {
        panic!()
    };
    let db = work.origin.db();
    db.execute(
        "UPDATE fleet_outbox SET work=?2 WHERE task=?1",
        [&task, &serde_json::to_string(&oversized).unwrap()],
    )
    .unwrap();
    let (_route, address) = work.owner.route(&work.pair);
    assert_eq!(work.sync(&task, address)["reply"], "error");
    assert!(work.owner.tasks().is_empty());
    let contact: i64 = db
        .query_row("SELECT contact FROM fleet_outbox WHERE task=?1", [&task], |r| r.get(0))
        .unwrap();
    assert_eq!(contact, 0);
    assert_eq!(work.paired(&task)["view"]["unconfirmed"], false);
    stop_goal(&mut work.origin, &work.stop);
    assert_eq!(work.paired(&task)["view"]["state"], "stopped");
}

#[test]
fn the_whole_start_call_must_fit_before_saving_or_recording_a_contact() {
    let mut work = Linked::new();
    let probe = work.assign("probe", "wait");
    for extra in [1, 0] {
        let FleetTaskCall::Start { work: assignment, .. } = sized_start(&work, &probe, 40 * 1024 + extra) else {
            panic!()
        };
        let key = if extra > 0 { "too-large" } else { "fits" };
        let request = work.request(key, &assignment.brief);
        assert!(serde_json::to_vec(&request["operation"]["assignment"]).unwrap().len() <= 40 * 1024);
        let saved = call(&mut work.origin.person, request);
        if extra > 0 {
            assert_eq!(saved["reply"], "error", "{saved}");
            assert_eq!(work.origin.tasks().len(), 1);
            continue;
        }
        assert_eq!(saved["result"], "assigned", "{saved}");
        let task = saved["tasks"][0].as_str().unwrap();
        let (_route, address) = work.owner.route(&work.pair);
        assert_ne!(work.sync(task, address)["reply"], "error");
        assert_eq!(work.owner.tasks().len(), 1);
    }
}

#[test]
fn a_cancelled_paired_assignment_is_still_activity_on_an_open_goal() {
    let mut work = Linked::new();
    let second = call(
        &mut work.origin.person,
        json!({
            "op":"change-goal","version":1,"key":format!("{:032x}",3),"project":work.read["project"],
            "thread":work.origin.thread,"change":{"kind":"add","turn":1,"text":"Check the second edition"}
        }),
    );
    assert_eq!(second["reply"], "goal-changed", "{second}");
    let goal = second["goal"]["goal"].as_str().unwrap();
    let mut request = work.request("cancel", "wait");
    request["operation"]["assignment"]["goal"]["goal"] = json!(goal);
    let saved = call(&mut work.origin.person, request);
    assert_eq!(saved["result"], "assigned", "{saved}");
    let task = saved["tasks"][0].as_str().unwrap();
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, stopped) = terminal(
        &["stop-group", &work.origin.thread, saved["group"].as_str().unwrap()],
        "",
    );
    assert!(ok, "{stopped}");
    let page = call(&mut work.origin.person, work.read.clone());
    let goal = page["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["goal"] == goal)
        .unwrap();
    assert_eq!(goal["state"], "open");
    assert!(goal["scope"].is_null(), "{goal}");
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(ok && status.contains(task), "{status}");
    assert!(!status.contains("No message or assignment sent"), "{status}");
}

#[test]
fn after_losing_contact_on_assign_goal_the_terminal_offers_a_receipt_before_a_retry_that_can_start_work() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let offer = call(&mut work.origin.person, targets(&work.link, address));
    let proxy = TcpListener::bind(loopback()).unwrap();
    let first_contact = proxy.local_addr().unwrap();
    let inspection = std::thread::spawn(move || {
        relay(&proxy, address, true);
    });
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, printed) = terminal(
        &[
            "fleet",
            "assign-goal",
            work.read["project"].as_str().unwrap(),
            &work.pair.peer.id.0,
            &first_contact.to_string(),
            offer["response"]["linked"]["id"].as_str().unwrap(),
            work.stop["change"]["goal"].as_str().unwrap(),
            "1",
            "read",
            "fixture",
            "fixture",
            "high",
            "commands",
            "wait",
        ],
        "",
    );
    inspection.join().unwrap();
    assert!(!ok && printed.contains("unconfirmed"), "{printed}");
    assert!(work.owner.tasks().is_empty());
    let task = printed
        .lines()
        .find_map(|line| line.strip_prefix("Task "))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let parent = &work.origin.thread;
    let check = format!("fleet receipt {parent} {task} IP:PORT");
    let retry = format!("fleet sync {parent} {task} IP:PORT");
    let (ok, tasks) = terminal(&["tasks", parent], "");
    assert!(ok, "{tasks}");
    for advice in [&printed, &tasks] {
        let checked = advice.find(&check);
        let warned = advice.find("may start");
        let sent = advice.find(&retry);
        assert!(
            matches!((checked, warned, sent), (Some(c), Some(w), Some(s)) if c < w && w < s),
            "{advice}"
        );
    }
    let (ok, result) = terminal(&["fleet", "receipt", parent, task, &address.to_string()], "");
    assert!(!ok && result.contains("Awaiting confirmation"), "{result}");
    assert!(work.owner.tasks().is_empty());
    let (ok, result) = terminal(&["fleet", "sync", parent, task, &address.to_string()], "");
    assert!(ok && result.contains(task), "{result}");
    assert_eq!(work.owner.tasks().len(), 1);
}

#[test]
fn an_unconfirmed_retry_or_stop_does_not_direct_the_person_to_start_work() {
    let mut work = Linked::new();
    let task = work.assign("cancel", "wait");
    let parent = &work.origin.thread;
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let inactive = TcpListener::bind(loopback()).unwrap().local_addr().unwrap().to_string();
    let (ok, sent) = terminal(&["fleet", "sync", parent, &task, &inactive], "");
    assert!(!ok && sent.contains("unconfirmed"), "{sent}");
    let (ok, stopped) = terminal(&["fleet", "stop", parent, &task, &inactive], "");
    assert!(!ok && stopped.contains("Stop unconfirmed"), "{stopped}");
    assert!(
        sent.contains(&format!("crowbar-agent tasks {parent}")) && !sent.contains("fleet sync"),
        "{sent}"
    );
    assert!(
        stopped.contains(&format!("fleet stop {parent} {task} IP:PORT")) && !stopped.contains("fleet sync"),
        "{stopped}"
    );
    let (_route, address) = work.owner.route(&work.pair);
    let (ok, result) = terminal(&["fleet", "stop", parent, &task, &address.to_string()], "");
    assert!(ok && result.contains("Stopped"), "{result}");
    assert!(work.owner.tasks().is_empty());
}

#[test]
fn the_task_list_checks_current_assignments_beyond_the_first_page_of_goals() {
    let mut work = Linked::new();
    let mut request = work.request("last", "wait");
    for index in 1..=32 {
        let added = call(
            &mut work.origin.person,
            json!({
                "op":"change-goal","version":1,"project":work.read["project"],"thread":work.origin.thread,
                "key":format!("{:032x}",index+2),"change":{"kind":"add","turn":1,"text":format!("Check chapter {index}")}
            }),
        );
        assert_eq!(added["reply"], "goal-changed", "{added}");
        request["operation"]["assignment"]["goal"]["goal"] = added["goal"]["goal"].clone();
    }
    let first = call(&mut work.origin.person, work.read.clone());
    assert!(first["next"].is_number());
    let saved = call(&mut work.origin.person, request);
    let task = saved["tasks"][0].as_str().unwrap();
    let parent = work.origin.thread.clone();
    let directory = work.origin.directory.0.clone();
    let terminal = crate::codex::promotion::terminal(&directory, &work.origin.lever);
    let sync = format!("fleet sync {parent} {task} IP:PORT");
    let receipt = format!("fleet receipt {parent} {task} IP:PORT");
    let (ok, tasks) = terminal(&["tasks", &parent], "");
    assert!(ok && tasks.contains(&sync) && !tasks.contains(&receipt), "{tasks}");
    lifecycle::miss_contact(&mut work.origin, task);
    let (ok, tasks) = terminal(&["tasks", &parent], "");
    assert!(
        ok && tasks.contains(&receipt) && tasks.contains("may start") && tasks.contains(&sync),
        "{tasks}"
    );
    assert!(work.owner.tasks().is_empty());
}
