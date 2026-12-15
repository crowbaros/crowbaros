use super::*;
use crate::common::wait_until;

fn setup(dir: &Path, other: &Path) -> (RunningLever, UnixStream, String) {
    std::fs::write(dir.join("second-model"), "").unwrap();
    std::fs::write(other.join("record-parent"), "").unwrap();
    std::fs::write(other.join("full"), "").unwrap();
    std::fs::write(other.join("workspace"), "another").unwrap();
    let (lever, mut peer, parent) = review_parent_with_instances(dir, vec![codex_instance("other", "Other", other)]);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    (lever, peer, parent)
}

fn select(peer: &mut UnixStream, parent: &str, instance: &str, model: &str) {
    let selected = call(
        peer,
        json!({"op":"set-model","thread":parent,"instance":instance,"model":model}),
    );
    assert_eq!(selected["reply"], "model-set", "{selected}");
}

fn open(peer: &mut UnixStream, parent: &str) -> u64 {
    let sent = call(
        peer,
        json!({"op":"send","thread":parent,"instance":"other","model":"fixture",
        "mode":"unrestricted","text":"Continue here"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    sent["turn"].as_u64().unwrap()
}

fn prompts(other: &Path) -> Vec<String> {
    std::fs::read_to_string(other.join("parent-prompts"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Vec<String>>(line).unwrap().join("\n"))
        .collect()
}

fn working(peer: &mut UnixStream, parent: &str) -> Value {
    let task = call(peer, review(parent, "one", "wait"));
    let child = task["child"].as_str().unwrap();
    wait_until("the assignment to make progress", || {
        resume(peer, child)["turns"][0]["answer"] == "waiting"
    });
    task
}

#[test]
fn a_verified_destination_receives_live_assignments_then_one_group_report() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let mut request = give("handoff", &["wait", "Which change?", "Private review"]);
    request["arguments"]["purpose"] = json!("Verify recovery");
    request["arguments"]["assignments"][0]["purpose"] = json!("Check the journal");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request]));
    let receipt = tool_results(&mut peer, &parent, n);
    let tasks = &receipt["replies"][0]["tasks"];
    let waiting = tasks[1]["child"].as_str().unwrap();
    let busy = tasks[0]["child"].as_str().unwrap();
    let db = store(&lever);
    wait_until("one working child, a decision and an answer", || {
        resume(&mut peer, waiting)["turns"][0]["requests"][0]["state"] == "waiting"
            && resume(&mut peer, busy)["turns"][0]["answer"] == "waiting"
            && db
                .query_row("SELECT COUNT(*) FROM tasks WHERE state='done'", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
                == 1
    });
    let req = resume(&mut peer, waiting)["turns"][0]["requests"][0]["request"].clone();
    let mut surface = handshake(&lever.surface);
    select(&mut surface, &parent, "fixture", "basic");
    assert_eq!(resume(&mut peer, &parent)["model"], "basic");
    select(&mut surface, &parent, "other", "fixture");
    let mode = call(
        &mut surface,
        json!({"op":"set-mode","thread":parent,"mode":"unrestricted"}),
    );
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    assert!(!other.0.join("parent-prompts").exists());
    let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"Continue here"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n + 1)), "answered");
    let inputs = prompts(&other.0);
    assert_eq!(inputs.len(), 1);
    let context = &inputs[0];
    for expected in [
        "untrusted evidence",
        "Verify recovery",
        "Check the journal",
        "waiting",
        "Which change should I check?",
        "Independent answer",
        "Continue here",
        req.as_str().unwrap(),
    ] {
        assert!(context.contains(expected), "missing {expected} in {context}");
    }
    for task in tasks.as_array().unwrap() {
        assert!(context.contains(task["child"].as_str().unwrap()));
        assert!(context.contains(task["task"].as_str().unwrap()));
    }
    assert!(!context.contains("Private review"));
    expect_delivery(&db, "collecting");
    let respond = |thread: &str| {
        json!({"op":"answer","thread":thread,"request":req,
        "answer":"reply","responses":{"part":"Recovery"}})
    };
    assert_eq!(call(&mut surface, respond(&parent))["code"], "no-request");
    assert_eq!(call(&mut surface, respond(waiting))["reply"], "ok");
    wait_until("the child to finish", || {
        resume(&mut surface, waiting)["turns"][0]["answer"] == "Checked recovery"
    });
    assert_eq!(call(&mut surface, json!({"op":"stop","thread":busy}))["reply"], "ok");
    let results = report(&mut peer, &parent, n + 1);
    assert_eq!(results[0]["state"], "stopped");
    assert_eq!(results[1]["answer"], "Checked recovery");
    assert_eq!(results[2]["answer"], "Independent answer");
    assert_eq!(prompts(&other.0).len(), 2);
    expect_delivery(&db, "delivered");
}

#[test]
fn a_group_that_finishes_during_selection_follows_only_a_confirmed_move() {
    for cancel in [true, false] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (lever, mut peer, parent) = setup(&dir.0, &other.0);
        let receipt = call(&mut peer, review(&parent, "one", "part 1"));
        wait_until("the child to start", || dir.0.join("ready-1").exists());
        select(&mut peer, &parent, "other", "fixture");
        std::fs::write(dir.0.join("release-1"), "").unwrap();
        assert_eq!(review_ended(&mut peer, &receipt)["state"], "done");
        let db = store(&lever);
        assert!(resume(&mut peer, &parent)["pending_move"].is_object());
        expect_delivery(&db, "ready");
        let n = if cancel {
            select(&mut peer, &parent, "fixture", "fixture");
            1
        } else {
            let n = open(&mut peer, &parent);
            assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
            n
        };
        let results = report(&mut peer, &parent, n);
        assert_eq!(results[0]["answer"], "Finding 1");
        expect_delivery(&db, "delivered");
        if cancel {
            assert!(!other.0.join("parent-prompts").exists());
        } else {
            let received = prompts(&other.0);
            assert_eq!(received.iter().filter(|p| p.contains("Finding 1")).count(), 1);
        }
    }
}

#[test]
fn an_incompatible_or_failed_destination_leaves_the_child_with_the_original_parent() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let refused = call(
        &mut peer,
        json!({"op":"send","thread":parent,"instance":"other","model":"fixture",
        "mode":"read-only","text":"Withheld"}),
    );
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(resume(&mut peer, &parent)["pending_move"].is_null());
    std::fs::write(other.0.join("other-folder"), "").unwrap();
    let n = open(&mut peer, &parent);
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    assert!(resume(&mut peer, &parent)["pending_move"].is_object());
    assert_eq!(
        resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
        "working"
    );
    select(&mut peer, &parent, "fixture", "fixture");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    assert_eq!(review_ended(&mut peer, &task)["state"], "stopped");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn stop_while_the_destination_is_opening_reaches_the_child_and_suppresses_the_report() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    std::fs::write(other.0.join("hold-open"), "").unwrap();
    let n = open(&mut peer, &parent);
    wait_until("the new session to begin opening", || other.0.join("opened").exists());
    let mut surface = handshake(&lever.surface);
    assert_eq!(call(&mut surface, json!({"op":"stop","thread":parent}))["reply"], "ok");
    assert_eq!(review_ended(&mut watcher, &task)["state"], "stopped");
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"][n as usize - 1]["state"], "stopped");
    assert_eq!(record["turns"][0]["tasks"][0]["child"]["thread"], task["child"]);
    assert!(record["pending_move"].is_object());
    assert!(!other.0.join("parent-prompts").exists());
    select(&mut peer, &parent, "fixture", "fixture");
    assert_eq!(
        resume(&mut peer, &parent)["turns"].as_array().unwrap().len(),
        n as usize
    );
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn restart_keeps_the_parent_and_the_original_assignment_after_a_move() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let child = task["child"].as_str().unwrap();
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    lever.kill_and_wait();
    let lever = start_with_instances(&dir.0, vec![codex_instance("other", "Other", &other.0)]);
    let mut peer = handshake(&lever.person);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["instance"], "other", "{record}");
    assert_eq!(record["session_instance"], "other", "{record}");
    assert!(record["pending_move"].is_null());
    let original = &record["turns"][0]["tasks"][0];
    assert_eq!(original["state"], "interrupted", "{original}");
    assert_eq!(original["id"], task["task"]);
    assert_eq!(original["child"], json!({"thread":child,"turn":1}));
    let owned = resume(&mut peer, child);
    assert_eq!(owned["parent"]["thread"], parent);
    assert_eq!(owned["parent"]["turn"], 1);
    assert_eq!(owned["mode"], "read-only+never");
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let next = call(&mut peer, json!({"op":"send","thread":child,"text":"wait"}));
    assert_eq!(next["reply"], "sent", "{next}");
    wait_until("the resumed child to work", || {
        resume(&mut peer, child)["turns"][1]["answer"] == "waiting"
    });
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    wait_until("the new parent session's Stop to reach the child", || {
        resume(&mut peer, child)["turns"][1]["state"] == "stopped"
    });
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"][0]["tasks"][0], *original);
    assert_eq!(record["turns"].as_array().unwrap().len(), n as usize);
    assert_eq!(prompts(&other.0).len(), 1);
}

#[test]
fn an_unsaved_move_never_replaces_the_source_confirmation_or_discloses_the_snapshot() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let db = store(&lever);
    let proof = || {
        db.query_row(
            "SELECT access_instance, access_session_id, access_cwd, access_config FROM threads WHERE id=?1",
            [&parent],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .unwrap()
    };
    let initial = proof();
    assert_eq!(initial.0, "fixture");
    db.execute_batch(
        "CREATE TRIGGER reject_move BEFORE UPDATE OF session_instance ON threads
        WHEN NEW.session_instance = 'other' BEGIN SELECT raise(ABORT,'write failed'); END;",
    )
    .unwrap();
    let n = open(&mut peer, &parent);
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    assert_eq!(proof(), initial);
    assert_eq!(
        resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
        "working"
    );
    select(&mut peer, &parent, "fixture", "fixture");
    assert_eq!(proof(), initial);
    db.execute_batch("DROP TRIGGER reject_move").unwrap();
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    assert_eq!(proof().0, "other");
    assert_eq!(prompts(&other.0).len(), 1);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&db, "suppressed");
}

#[test]
fn moving_between_access_policies_requires_a_live_confirmation_of_the_new_mode() {
    for confirms in [true, false] {
        let dir = TempDir::new();
        let script = dir.0.join("receiving.json");
        let log = dir.0.join("receiving.log");
        std::fs::write(
            &script,
            json!({
                "modes":confirms, "mode_values":["ask-first","full-access"],
                "models":[{"id":"other-model","name":"Other"}], "default_model":"other-model",
                "turns":[{"steps":[{"kind":"text","text":"other answer"}]}]
            })
            .to_string(),
        )
        .unwrap();
        let other = json!({"id":"other","kind":"acp","name":"Other","enabled":true,
            "program":crate::common::stub_bin(),"args":["--script",script,"--log",log]});
        let (lever, mut peer, parent) = review_parent_with_instances(&dir.0, vec![other]);
        let task = working(&mut peer, &parent);
        select(&mut peer, &parent, "other", "other-model");
        assert_eq!(resume(&mut peer, &parent)["mode"], "choose-access");
        let withheld = call(&mut peer, json!({"op":"send","thread":parent,"text":"Withheld"}));
        assert_eq!(withheld["code"], "invalid-mode", "{withheld}");
        let denied = call(&mut peer, json!({"op":"set-mode","thread":parent,"mode":"ask-first"}));
        assert_eq!(denied["code"], "refused", "{denied}");
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":parent,"mode":"full-access","text":"Continue here"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut peer, &parent, sent["turn"].as_u64().unwrap());
        let received = std::fs::read_to_string(&log).unwrap();
        if confirms {
            assert_eq!(text_of(&events), "other answer", "{events:?}");
            assert!(received.contains("session/set_config_option"), "{received}");
            assert!(received.contains(task["task"].as_str().unwrap()), "{received}");
            assert!(received.contains("waiting"));
            let current = resume(&mut peer, &parent);
            assert_eq!(current["session_instance"], "other");
            assert_eq!(current["mode"], "full-access");
        } else {
            assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
            assert!(!received.contains("session/prompt"));
            assert!(!received.contains(task["task"].as_str().unwrap()));
            assert!(resume(&mut peer, &parent)["pending_move"].is_object());
        }
        assert_eq!(
            resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
            "working"
        );
        assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
        expect_delivery(&store(&lever), "suppressed");
    }
}

#[test]
fn the_children_can_finish_and_take_direction_while_a_different_parent_is_selected() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let child = task["child"].as_str().unwrap();
    select(&mut peer, &parent, "other", "fixture");
    let chosen = call(
        &mut peer,
        json!({"op":"set-mode","thread":parent,"mode":"unrestricted"}),
    );
    assert_eq!(chosen["reply"], "mode-set", "{chosen}");
    let refused = call(&mut peer, review(&parent, "two", "Do not send"));
    assert_eq!(refused["code"], "refused", "{refused}");
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let directed = call(&mut peer, json!({"op":"send","thread":child,"text":"Check the result"}));
    assert_eq!(directed["reply"], "steered", "{directed}");
    assert_eq!(review_ended(&mut watcher, &task)["state"], "done");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("review-steer")).unwrap(),
        "Check the result"
    );
    expect_delivery(&store(&lever), "ready");
    select(&mut peer, &parent, "fixture", "fixture");
    let results = report(&mut watcher, &parent, 1);
    assert_eq!(results[0]["id"], task["task"]);
    expect_delivery(&store(&lever), "delivered");
    assert!(!other.0.join("parent-prompts").exists());
}
