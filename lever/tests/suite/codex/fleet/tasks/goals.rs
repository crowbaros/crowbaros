use super::*;

fn conversation(machine: &mut Machine) -> (Value, Value) {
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
            "mode":"unrestricted","text":"Check references","draft_key":"first"
        }),
    );
    assert_eq!(first["reply"], "sent", "{first}");
    machine.thread = first["thread"].as_str().unwrap().to_owned();
    let thread = &machine.thread;
    assert_eq!(text_of(&turn_events(person, thread, 1)), "answered");
    let changed = call(
        person,
        json!({
            "op":"change-goal","project":project,"thread":thread,"version":1,"key":format!("{:032x}",1),
            "change":{"kind":"add","turn":1,"text":"Check references"}
        }),
    );
    assert_eq!(changed["reply"], "goal-changed", "{changed}");
    let goal = &changed["goal"]["goal"];
    let start = call(
        person,
        json!({
            "op":"send","thread":thread,"conversation":project,"draft_key":"second","expected_mode":"unrestricted",
            "workspace":{"type":"root","folder":folder},"text":"Read citations","goal":{"goal":goal,"expected_revision":1}
        }),
    );
    assert_eq!(start["turn"], 2, "{start}");
    assert_eq!(text_of(&turn_events(person, thread, 2)), "answered");
    let read = json!({"op":"project-goals","project":project,"thread":thread,"version":1});
    let stop = json!({
        "op":"change-goal","project":project,"thread":thread,"version":1,"key":format!("{:032x}",2),
        "change":{"kind":"stop","goal":goal,"expected_revision":1}
    });
    (read, stop)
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
fn an_outgoing_assignment_stays_with_the_giving_goal_across_an_offline_stop() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (read, stop) = conversation(&mut origin);
    let (route, address) = owner.route(&pair);
    let (_, task) = assign(&mut origin, 2, "given", member(&pair, &owner, "wait"));
    let task = task.as_str();
    assert_eq!(origin.status(task, address, false).state, State::Working);
    let status = call(&mut origin.person, read);
    assert_eq!(status["goals"][0]["scope"]["working"], 1, "{status}");
    assert_eq!(status["goals"][0]["scope"]["starting"], 0);
    drop(route);
    stop_goal(&mut origin, &stop);
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopping");
    assert_eq!(owner.tasks()[0]["state"], "working");
    origin.restart();
    let (_route, address) = owner.route(&pair);
    origin.status(task, address, false);
    owner.wait_for("stopped", 1);
    assert_eq!(origin.status(task, address, false).state, State::Stopped);
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_project_notice_counts_a_pending_paired_stop_only_for_the_reporting_goal() {
    for same_goal in [false, true] {
        let mut origin = Machine::new();
        let mut owner = Machine::new();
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
