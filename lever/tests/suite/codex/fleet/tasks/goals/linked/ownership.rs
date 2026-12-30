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
    let unlinked = call(
        &mut work.origin.person,
        json!({"op":"linked-project","action":"unlink","link":work.link}),
    );
    assert_eq!(unlinked["result"], "unlinked", "{unlinked}");
    assert_eq!(work.paired(&task)["unlinked"], true);
    let directory = work.origin.directory.0.clone();
    let terminal = crate::codex::promotion::terminal(&directory, &work.origin.lever);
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
    assert_eq!(state(), ("delivered".to_owned(), None, Some(4)));
    assert_eq!(groups::report(&mut watcher, &thread, 3)[0]["answer"], "Finding 1");
    let recipient: String = db
        .query_row(
            "SELECT goal FROM goal_turns WHERE thread=?1 AND turn=4",
            [&thread],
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
