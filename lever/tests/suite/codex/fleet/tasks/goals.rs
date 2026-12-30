mod linked;

use super::*;

fn first_message(machine: &mut Machine, mode: &str, text: &str) -> Value {
    let folder = machine.directory.0.join("Book");
    std::fs::create_dir(&folder).unwrap();
    let person = &mut machine.person;
    let project = call(person, json!({"op":"open-project","path":folder}))["project"].clone();
    assert!(project.is_string());
    call(person, json!({"op":"models","instance":"fixture","cwd":folder}));
    let first = call(
        person,
        json!({
            "op":"send","project":project,"conversation":project,"cwd":folder,"instance":"fixture",
            "mode":mode,"text":text,"draft_key":"first"
        }),
    );
    assert_eq!(first["reply"], "sent", "{first}");
    first["thread"].as_str().unwrap().clone_into(&mut machine.thread);
    project
}

fn first_goal(machine: &mut Machine, project: &Value) -> (Value, Value) {
    let person = &mut machine.person;
    let thread = &machine.thread;
    let changed = call(
        person,
        json!({
            "op":"change-goal","project":project,"thread":thread,"version":1,"key":format!("{:032x}",1),
            "change":{"kind":"add","turn":1,"text":"Check references"}
        }),
    );
    assert_eq!(changed["reply"], "goal-changed", "{changed}");
    let goal = &changed["goal"]["goal"];
    let read = json!({"op":"project-goals","project":project,"thread":thread,"version":1});
    let stop = json!({
        "op":"change-goal","project":project,"thread":thread,"version":1,"key":format!("{:032x}",2),
        "change":{"kind":"stop","goal":goal,"expected_revision":1}
    });
    (read, stop)
}

fn conversation(machine: &mut Machine) -> (Value, Value) {
    let project = first_message(machine, "unrestricted", "Check references");
    assert_eq!(
        text_of(&turn_events(&mut machine.person, &machine.thread, 1)),
        "answered"
    );
    let (read, stop) = first_goal(machine, &project);
    message_goal(machine, &read, &stop);
    (read, stop)
}

fn message_goal(machine: &mut Machine, read: &Value, stop: &Value) {
    let project = &read["project"];
    let person = &mut machine.person;
    let thread = &machine.thread;
    let folder = machine.directory.0.join("Book");
    let goal = &stop["change"]["goal"];
    let start = call(
        person,
        json!({
            "op":"send","thread":thread,"conversation":project,"draft_key":"second","expected_mode":"unrestricted",
            "workspace":{"type":"root","folder":folder},"text":"Read citations","goal":{"goal":goal,"expected_revision":1}
        }),
    );
    assert_eq!(start["turn"], 2, "{start}");
    assert_eq!(text_of(&turn_events(person, thread, 2)), "answered");
}

fn assign(origin: &mut Machine, turn: u64, key: &str, assignment: FleetAssignment) -> (String, String) {
    let request_group = FleetRequest::Assign {
        thread: origin.thread.clone(),
        turn,
        key: key.into(),
        purpose: None,
        assignments: vec![assignment],
    };
    let FleetReply::Assigned { group, mut tasks, .. } = request(&mut origin.person, request_group) else {
        panic!("no group")
    };
    assert_eq!(tasks.len(), 1);
    (group, tasks.pop().unwrap())
}

fn stop_goal(machine: &mut Machine, stop: &Value) {
    let reply = call(&mut machine.person, stop.clone());
    assert_eq!(reply["goal"]["state"], "stopped", "{reply}");
}

#[test]
fn an_incoming_assignment_does_not_belong_to_the_receiving_threads_last_goal() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (read, stop) = conversation(&mut owner);
    let (_route, address) = owner.route(&pair);
    for key in ["before", "after"] {
        let (_, tasks) = origin.start_group(key, vec![member(&pair, &owner, "wait")]);
        let task = &tasks[0];
        let receipt = origin.status(task, address, false);
        assert_eq!(receipt.state, State::Working);
        let child = receipt.child.unwrap().thread;
        let status = call(&mut owner.person, read.clone());
        assert_eq!(status["reply"], "project-goals", "{status}");
        assert!(status["goals"][0].get("scope").is_none(), "{status}");
        if key == "before" {
            stop_goal(&mut owner, &stop);
        }
        let rows = owner.tasks();
        let attached = rows.iter().find(|t| t["child"]["thread"] == child).unwrap();
        assert_ne!(attached["group_stopped"], true);
        assert_eq!(origin.status(task, address, false).state, State::Working);
        origin.status(task, address, true);
        owner.wait_for("stopped", if key == "before" { 1 } else { 2 });
        assert_eq!(origin.status(task, address, false).state, State::Stopped);
    }
}

#[test]
fn goal_shutdown_an_incoming_assignment_ignores_only_the_stop_of_an_unrelated_local_goal() {
    for whole_thread in [false, true] {
        let mut origin = Machine::new();
        let mut owner = Machine::new();
        let pair = pair_machines(&origin.lever, &owner.lever);
        let (read, stop) = conversation(&mut owner);
        let (_route, address) = owner.route(&pair);
        let (_, tasks) = origin.start_group("incoming", vec![member(&pair, &owner, "wait")]);
        let task = &tasks[0];
        let folder = owner.directory.0.join("Book");
        let hold = owner.directory.0.join("hold-interrupt");
        std::fs::write(&hold, "").unwrap();
        let start = call(
            &mut owner.person,
            json!({
                "op":"send","thread":owner.thread,"conversation":read["project"],"draft_key":"active",
                "expected_mode":"unrestricted","workspace":{"type":"root","folder":folder},
                "text":"wait","goal":{"goal":stop["change"]["goal"],"expected_revision":1}
            }),
        );
        assert_eq!(start["turn"], 3, "{start}");
        read_until(&mut owner.person, |event| {
            event["event"] == "text" && event["turn"] == 3
        });
        if whole_thread {
            let reply = call(&mut owner.person, json!({"op":"stop","thread":owner.thread}));
            assert_eq!(reply["reply"], "ok", "{reply}");
        } else {
            stop_goal(&mut owner, &stop);
        }
        wait_until("interrupted parent", || owner.directory.0.join("interrupts").exists());
        let receipt = origin.status(task, address, false);
        let state = resume(&mut owner.person, &owner.thread);
        std::fs::remove_file(hold).unwrap();
        assert_eq!(state["turns"][2]["state"], "working", "{state}");
        if whole_thread {
            assert_eq!(receipt.state, State::Refused);
            assert!(owner.tasks().is_empty());
        } else {
            assert_eq!(receipt.state, State::Working);
            assert_eq!(origin.status(task, address, false).child, receipt.child);
            origin.status(task, address, true);
            owner.wait_for("stopped", 1);
        }
    }
}

#[test]
fn an_outgoing_assignment_stays_with_the_giving_goal_across_an_offline_stop() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (read, stop) = conversation(&mut origin);
    let (route, address) = owner.route(&pair);
    let (_, task) = assign(&mut origin, 2, "given", member(&pair, &owner, "wait"));
    let task = task.as_str();
    assert_eq!(origin.status(task, address, false).state, State::Working);
    let status = call(&mut origin.person, read.clone());
    assert!(status["goals"][0].get("pending_stops").is_none());
    assert_eq!(status["goals"][0]["scope"]["working"], 1, "{status}");
    assert_eq!(status["goals"][0]["scope"]["starting"], 0);
    drop(route);
    let receipt = call(&mut origin.person, stop.clone());
    let pending = json!([origin.thread]);
    assert_eq!(receipt["goal"]["state"], "stopped", "{receipt}");
    assert_eq!(receipt["pending_stops"], pending, "{receipt}");
    assert!(receipt["goal"].get("pending_stops").is_none());
    assert_eq!(
        call(&mut origin.person, read.clone())["goals"][0]["pending_stops"],
        pending
    );
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopping");
    assert_eq!(owner.tasks()[0]["state"], "working");
    origin.restart();
    assert_eq!(
        call(&mut origin.person, read.clone())["goals"][0]["pending_stops"],
        pending
    );
    let again = call(&mut origin.person, stop.clone());
    assert_eq!(again["goal"], receipt["goal"]);
    assert_eq!(again["pending_stops"], pending);
    let resume_goal = json!({"op":"change-goal","project":read["project"],"thread":origin.thread,
        "version":1,"key":format!("{:032x}",3),
        "change":{"kind":"resume","goal":stop["change"]["goal"],"expected_revision":2}});
    let resumed = call(&mut origin.person, resume_goal);
    assert_eq!(resumed["goal"]["state"], "open", "{resumed}");
    let open = call(&mut origin.person, read.clone());
    assert_eq!(open["goals"][0]["pending_stops"], pending);
    assert!(open["goals"][0].get("scope").is_none());
    let mut history = read.clone();
    history["goal"] = stop["change"]["goal"].clone();
    let past = call(&mut origin.person, history);
    assert_eq!(past["goals"][1], receipt["goal"]);
    let (_route, address) = owner.route(&pair);
    origin.status(task, address, false);
    owner.wait_for("stopped", 1);
    assert_eq!(origin.status(task, address, false).state, State::Stopped);
    let confirmed = call(&mut origin.person, read);
    assert!(confirmed["goals"][0].get("pending_stops").is_none(), "{confirmed}");
    let replay = call(&mut origin.person, stop);
    assert_eq!(replay["goal"], receipt["goal"]);
    assert!(replay.get("pending_stops").is_none(), "{replay}");
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn goal_shutdown_nested_stop_reaches_the_outer_task_before_its_first_update() {
    let mut origin = Machine::new();
    std::fs::remove_file(origin.directory.0.join("limited-tools")).unwrap();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (read, stop) = conversation(&mut origin);
    let (_route, address) = owner.route(&pair);
    let mut local = crate::codex::limited_task(&origin.thread, "read", "wait");
    local["turn"] = json!(2);
    let delegated = call(&mut origin.person, local);
    assert_eq!(delegated["reply"], "delegated", "{delegated}");
    let child = delegated["tasks"][0]["child"].as_str().unwrap().to_owned();
    wait_until("the local assignment to start", || {
        resume(&mut origin.person, &child)["turns"][0]["answer"] == "waiting"
    });
    let parent = std::mem::replace(&mut origin.thread, child);
    let (_, task) = assign(&mut origin, 1, "review", member(&pair, &owner, "wait"));
    assert_eq!(origin.status(&task, address, false).state, State::Working);
    origin.restart();
    let mut watcher = handshake(&origin.lever.surface);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &parent);
    stop_goal(&mut origin, &stop);
    let event = read_until(&mut watcher, |e| {
        e["event"] == "task" && e["task"]["group"] == delegated["group"] && e["task"]["group_stopped"] == true
    });
    let rows = call(&mut origin.person, json!({"op":"tasks","thread":parent}));
    let expected = &rows["tasks"][0];
    assert_eq!(expected["delegates"]["pending_stops"], json!([origin.thread]), "{rows}");
    assert_eq!(event["task"]["delegates"], expected["delegates"], "{event}");
    let page = call(&mut origin.person, read);
    assert_eq!(page["goals"][0]["state"], "stopped", "{page}");
    assert_eq!(page["goals"][0]["pending_stops"], json!([origin.thread]), "{page}");
    assert_eq!(owner.tasks()[0]["state"], "working");
    origin.status(&task, address, false);
    owner.wait_for("stopped", 1);
    assert_eq!(origin.status(&task, address, false).state, State::Stopped);
}

#[test]
fn a_project_notice_counts_a_pending_paired_stop_only_for_the_reporting_goal() {
    for same_goal in [false, true] {
        let mut origin = Machine::new();
        let owner = Machine::new();
        let pair = pair_machines(&origin.lever, &owner.lever);
        let (read, stop) = conversation(&mut origin);
        let (_route, address) = owner.route(&pair);
        let (group, pending) = assign(&mut origin, 2, "earlier", member(&pair, &owner, "wait"));
        assert_eq!(origin.status(&pending, address, false).state, State::Working);
        let request_stop = json!({"op":"stop-group","thread":origin.thread,"group":group});
        assert_eq!(call(&mut origin.person, request_stop)["reply"], "ok");
        let project = &read["project"];
        let goal = if same_goal {
            stop["change"]["goal"].clone()
        } else {
            let changed = call(
                &mut origin.person,
                json!({
                    "op":"change-goal","project":project,"thread":origin.thread,"version":1,"key":format!("{:032x}",3),
                    "change":{"kind":"add","turn":1,"text":"Compare the endings"}
                }),
            );
            assert_eq!(changed["reply"], "goal-changed", "{changed}");
            changed["goal"]["goal"].clone()
        };
        let prompt = |key: &str, text: &str| {
            json!({
                "op":"send","thread":origin.thread,"conversation":project,"draft_key":key,"expected_mode":"unrestricted",
                "workspace":{"type":"root","folder":origin.directory.0.join("Book")},"text":text,
                "goal":{"goal":goal,"expected_revision":1}
            })
        };
        let sent = call(&mut origin.person, prompt("third", "Last paragraph"));
        assert_eq!(sent["turn"], 3, "{sent}");
        let wait = prompt("fourth", "wait");
        assert_eq!(text_of(&turn_events(&mut origin.person, &origin.thread, 3)), "answered");
        let (_, reporting) = assign(&mut origin, 3, "review", member(&pair, &owner, "part 1"));
        assert_eq!(origin.status(&reporting, address, false).state, State::Working);
        let mut watcher = handshake(&origin.lever.surface);
        resume(&mut watcher, &origin.thread);
        assert_eq!(call(&mut origin.person, wait)["turn"], 4);
        read_until(&mut watcher, |v| v["event"] == "text" && v["text"] == "waiting");
        owner.release(1);
        owner.wait_for("done", 1);
        assert_eq!(
            origin.status(&reporting, address, false).result.as_deref(),
            Some("Finding 1")
        );
        let note = read_until(&mut watcher, |v| v["event"] == "note");
        assert_eq!(note["turn"], 4);
        let notices = std::fs::read_to_string(origin.directory.0.join("notices")).unwrap();
        let said: String = serde_json::from_str(notices.lines().last().unwrap()).unwrap();
        for text in [note["text"].as_str().unwrap(), &said] {
            assert_eq!(text.contains("1 paired task has no final report."), same_goal, "{text}");
            assert_ne!(text.contains("No other task is running."), same_goal, "{text}");
        }
    }
}
