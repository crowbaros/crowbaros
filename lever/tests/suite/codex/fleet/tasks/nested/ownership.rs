use super::*;

fn completed(sibling: bool) -> (Machine, Machine, String, String) {
    let mut origin = Machine::new();
    std::fs::remove_file(origin.directory.0.join("limited-tools")).unwrap();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let mut give = limited_task(&origin.thread, "first", "part 1");
    if sibling {
        let other = limited_task(&origin.thread, "beside", "wait");
        give["assignments"]
            .as_array_mut()
            .unwrap()
            .push(other["assignments"][0].clone());
    }
    let started = call(&mut origin.person, give);
    assert_eq!(started["reply"], "delegated", "{started}");
    let reader = started["tasks"][0]["child"].as_str().unwrap().to_owned();
    wait_until("the first assignment to start", || {
        origin.directory.0.join("ready-1").exists()
    });
    let parent = std::mem::replace(&mut origin.thread, reader);
    let (_, tasks) = origin.start_group("paired", vec![member(&pair, &owner, "wait")]);
    assert_eq!(origin.status(&tasks[0], address, false).state, State::Working);
    lifecycle::miss_contact(&mut origin, &tasks[0]);
    assert_eq!(lifecycle::close(&mut origin, &tasks[0])["result"], "closed-task");
    origin.release(1);
    wait_until("the completed reader", || {
        let page = call(&mut origin.person, json!({"op":"tasks","thread":parent}));
        page["tasks"][0]["state"] == "done"
            && (sibling || !page["tasks"][0]["return_pending"].as_bool().unwrap_or(false))
            && resume(&mut origin.person, &origin.thread)["working"] == false
            && resume(&mut origin.person, &parent)["working"] == false
    });
    let reader = std::mem::replace(&mut origin.thread, parent);
    let group = started["group"].as_str().unwrap().to_owned();
    (origin, owner, reader, group)
}

#[test]
fn a_closed_wait_belongs_to_the_original_assignment_when_the_child_is_reused() {
    let (mut origin, mut owner, reader, first) = completed(false);
    let record = resume(&mut origin.person, &origin.thread);
    let mut give = limited_task(&origin.thread, "again", "wait");
    give["turn"] = record["turns"].as_array().unwrap().last().unwrap()["turn"].clone();
    give["assignments"][0]["continue_child"] = json!(reader);
    let next = call(&mut origin.person, give);
    assert_eq!(next["reply"], "delegated", "{next}");
    assert_eq!(next["tasks"][0]["child"], reader);
    wait_until("the second assignment", || {
        resume(&mut origin.person, &reader)["turns"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["answer"]
            == "waiting"
    });
    let stop = json!({"op":"stop-group","thread":origin.thread,"group":next["group"]});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    origin.wait_for("stopped", 1);
    origin.restart();
    let tasks = origin.tasks();
    assert_eq!(tasks.iter().find(|t| t["group"] == first).unwrap()["state"], "done");
    let later: TaskSummary =
        serde_json::from_value(tasks.iter().find(|t| t["group"] == next["group"]).unwrap().clone()).unwrap();
    assert_eq!(heading(&later), Some("Group stopped"));
    assert_eq!(owner.tasks()[0]["state"], "working");
}

#[test]
fn deletion_before_stop_preserves_an_unknown_outcome_without_claiming_a_stop() {
    let (mut origin, mut owner, reader, group) = completed(true);
    let request = json!({"op":"delete","thread":reader});
    assert_eq!(call(&mut origin.person, request)["reply"], "deleted");
    let before: TaskSummary = serde_json::from_value(origin.tasks().remove(0)).unwrap();
    assert!(before.child.is_none() && before.delegates_status().is_none());
    let stop = json!({"op":"stop-group","thread":origin.thread,"group":group});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    origin.wait_for("stopped", 1);
    origin.restart();
    let rows: Vec<TaskSummary> = serde_json::from_value(json!(origin.tasks())).unwrap();
    assert_eq!(TaskSummary::group_status(&rows), Some("Stop unconfirmed"));
    assert!(rows[0].supersedes(&before));
    assert_eq!(owner.tasks()[0]["state"], "working");
}

#[test]
fn a_stop_in_the_middle_reaches_the_original_assignment_as_one_update() {
    for closed in [false, true] {
        let mut origin = Machine::new();
        std::fs::remove_file(origin.directory.0.join("limited-tools")).unwrap();
        let (middle, _) = local(&mut origin, "chapter", "part 2");
        wait_until("chapter to start", || origin.directory.0.join("ready-2").exists());
        let root = std::mem::replace(&mut origin.thread, middle);
        let mut work = follow_up_in(origin, false);
        work.origin.release(2);
        let read = |work: &mut Nested| -> TaskSummary {
            let page = call(&mut work.origin.person, json!({"op":"tasks","thread":root}));
            serde_json::from_value(page["tasks"][0].clone()).unwrap()
        };
        wait_until("chapter to finish", || {
            read(&mut work).state == crowbar_protocol::lever::TaskState::Done
        });
        if closed {
            lifecycle::miss_contact(&mut work.origin, &work.task);
            assert_eq!(lifecycle::close(&mut work.origin, &work.task)["result"], "closed-task");
        }
        let before = read(&mut work);
        let stop = json!({"op":"stop","thread":work.parent});
        assert_eq!(call(&mut work.origin.person, stop)["reply"], "ok");
        let after = read(&mut work);
        assert!(after.supersedes(&before) && !before.supersedes(&after), "{after:?}");
        assert_eq!(after.delegates_status(), work.outer().delegates_status());
        assert_eq!(after.delegates.as_ref().unwrap().stop_unconfirmed, closed);
        assert_eq!(
            after.pending_stop_threads(&root).next(),
            (!closed).then_some(work.origin.thread.as_str())
        );
    }
}

#[test]
fn stopping_the_reader_directly_marks_its_open_assignment_but_not_a_finished_one() {
    for hold in [false, true] {
        let mut work = follow_up(hold);
        let stop = json!({"op":"stop","thread":work.origin.thread});
        assert_eq!(call(&mut work.origin.person, stop)["reply"], "ok");
        assert_eq!(
            work.origin.tasks().iter().find(|t| t["id"] == work.task).unwrap()["fleet"]["state"],
            "stopping"
        );
        for restart in [false, true] {
            if restart {
                work.origin.restart();
            }
            assert_eq!(
                work.outer().pending_stop_threads(&work.parent).next(),
                hold.then_some(work.origin.thread.as_str())
            );
        }
        assert_eq!(work.owner.tasks()[0]["state"], "working");
    }
}
