use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Child,
    Parent,
    Group,
}

#[test]
fn stopping_only_the_child_keeps_earlier_progress_in_the_stopped_result() {
    stop_repeat(Stop::Child, true);
    stop_repeat(Stop::Child, false);
}

#[test]
fn cancelling_one_repeat_from_the_parent_keeps_the_warning_even_without_public_progress() {
    stop_repeat(Stop::Parent, false);
    stop_repeat(Stop::Parent, true);
}

#[test]
fn stopping_the_group_suppresses_the_return_but_keeps_the_stopped_repeat_warning() {
    stop_repeat(Stop::Group, true);
    stop_repeat(Stop::Group, false);
}

fn stop_repeat(stop: Stop, public: bool) {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let fragment = "First line\nAnother step 📘";
    let brief = if public {
        std::fs::write(dir.0.join("partial-finding"), fragment).unwrap();
        "wait"
    } else {
        "Which change?"
    };
    let receipt = call(&mut peer, limited_task(&parent, "first", brief));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the first attempt", || {
        if public {
            resume(&mut peer, child)["turns"][0]["answer"] == fragment
        } else {
            tasks(&mut peer, &parent)[0]["waiting"] == true
        }
    });
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let held = &tasks(&mut peer, &parent)[0];
    let again = decision(&parent, held, json!({"kind":"send-again","task":held["id"]}));
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    assert_eq!(call(&mut peer, again.clone())["reply"], "ok");
    wait_until("the repeat's session check", || dir.0.join("checking-review").exists());
    let turn = match stop {
        Stop::Parent => {
            let cancel = json!({"name":"cancel_task","arguments":{"task":receipt["tasks"][0]["task"]}});
            let n = send_calls(&dir.0, &mut peer, &parent, json!([cancel]));
            assert_eq!(tool_results(&mut peer, &parent, n)["replies"][0]["reply"], "ok");
            n
        }
        Stop::Child | Stop::Group => {
            let op = if stop == Stop::Child {
                json!({"op":"stop","thread":child})
            } else {
                json!({"op":"stop-group","thread":parent,"group":receipt["group"]})
            };
            assert_eq!(call(&mut peer, op)["reply"], "ok");
            1
        }
    };
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    let event = task_ended(&mut drawer, &receipt);
    let check = |task: &Value, summary: bool| {
        assert_eq!(task["state"], "stopped", "{task}");
        assert_eq!(task["child"], json!({"thread":child,"turn":2}));
        assert_eq!(task["prompt_may_have_been_sent"], true, "{task}");
        assert_eq!(task["progress_turn"].as_u64(), public.then_some(1));
        assert_eq!(task["activity"].as_str(), (summary && public).then_some("First line"));
        assert_eq!(task["partial"].as_str(), (!summary && public).then_some(fragment));
        assert!(task["answer"].is_null() && task["next_task_result"].is_null());
        assert!(!task.to_string().contains("Which change"));
    };
    check(&event, true);
    let sources: (bool, bool) = store(&lever)
        .query_row(
            "SELECT a.review_source IS NOT NULL, b.review_source IS NOT NULL FROM turns a JOIN turns b
            ON a.thread_id=b.thread_id WHERE a.thread_id=?1 AND a.turn_number=1 AND b.turn_number=2",
            [child],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(sources, (true, false));
    if stop != Stop::Group {
        check(&report(&mut drawer, &parent, turn)[0], false);
    }
    let current = tasks(&mut peer, &parent);
    check(&current[0], true);
    let opened = resume(&mut drawer, &parent);
    assert_eq!(opened["turns"][0]["tasks"], current);
    let turns = opened["turns"].as_array().unwrap();
    assert_eq!(turns.len(), turn as usize + usize::from(stop != Stop::Group));
    if stop == Stop::Group {
        assert_eq!(current[0]["group_stopped"], true);
        expect_delivery(&store(&lever), "suppressed");
    } else {
        let prompt = turns.last().unwrap()["message"].as_str().unwrap();
        assert!(prompt.contains("Do not repeat an uncertain action.") && prompt.contains("stopped"));
        assert!(!prompt.contains("person chose to return") && !prompt.contains("Which change"));
        expect_delivery(&store(&lever), "delivered");
    }
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(
        listed.contains("stopped") && listed.contains("An earlier prompt may have been sent"),
        "{listed}"
    );
    assert_eq!(listed.contains("Last progress from turn 1 · First line"), public);
    assert!(!listed.contains("--send-again") && !listed.contains("--remaining") && !listed.contains("Which change"));
    let read = json!({"name":"task_result","arguments":{"task":receipt["tasks"][0]["task"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([read]));
    check(&tool_results(&mut peer, &parent, n)["replies"][0], false);
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let saved = &tasks(&mut peer, &parent)[0];
    check(saved, true);
    assert_eq!(call(&mut peer, again)["code"], "refused");
    for kind in ["resume", "send-again"] {
        let action = decision(&parent, saved, json!({"kind":kind,"task":saved["id"]}));
        assert_eq!(call(&mut peer, action)["code"], "refused");
    }
    assert_eq!(
        resume(&mut peer, &parent)["turns"].as_array().unwrap().len(),
        n as usize
    );
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        format!("{brief}\n")
    );
    expect_delivery(
        &store(&lever),
        if stop == Stop::Group { "suppressed" } else { "delivered" },
    );
}
