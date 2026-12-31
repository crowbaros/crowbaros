mod goals;
mod recovery;

use super::*;
use crate::common::steer;
use crate::common::wait_until;

fn setup(dir: &Path, other: &Path) -> (RunningLever, UnixStream, String) {
    setup_in(dir, other, Path::new("/tmp"))
}

fn setup_in(dir: &Path, other: &Path, cwd: &Path) -> (RunningLever, UnixStream, String) {
    std::fs::write(dir.join("second-model"), "").unwrap();
    std::fs::write(other.join("record-parent"), "").unwrap();
    std::fs::write(other.join("full"), "").unwrap();
    std::fs::write(other.join("workspace"), "another").unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(dir, vec![codex_instance("other", "Other", other)], cwd);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":cwd}));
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
    let task = call(peer, limited_task(parent, "one", "wait"));
    let task = &task["tasks"][0];
    let child = task["child"].as_str().unwrap();
    wait_until("the assignment to make progress", || {
        resume(peer, child)["turns"][0]["answer"] == "waiting"
    });
    task.clone()
}

#[test]
fn a_verified_destination_receives_live_assignments_then_one_group_report() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let mut request = give("handoff", &["wait", "Which change?", "Private review"]);
    request["arguments"]["purpose"] = json!("Verify recovery");
    request["arguments"]["assignments"][0]["purpose"] = json!("Check the journal");
    request["arguments"]["assignments"][2]["done_when"] = json!("Name the recovered files.");
    let mut changed = request.clone();
    changed["arguments"]["assignments"][2]["done_when"] = json!("List the missing files.");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request, request, changed]));
    let receipt = tool_results(&mut peer, &parent, n);
    assert_eq!(receipt["replies"][0], receipt["replies"][1]);
    assert!(receipt["replies"][2]["error"].is_string());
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
        "\"report_suppressed\":false",
        "waiting",
        "Which change should I check?",
        "The state done describes the child turn",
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
    let live: Vec<Value> = serde_json::from_str(context.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    assert!(live[0].get("conditions").is_none() && live[1].get("conditions").is_none());
    assert_eq!(live[1]["decisions"][0]["request"], req);
    assert_eq!(live[2]["decisions"], json!([]));
    assert_eq!(live[2]["conditions"], json!({"done_when":"Name the recovered files."}));
    assert_eq!(live[2]["state"], "done");
    assert_eq!(live[2]["answer"], "answered");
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
    assert_eq!(results[2]["conditions"], live[2]["conditions"]);
    assert_eq!(results[2]["answer"], live[2]["answer"]);
    assert_eq!(prompts(&other.0).len(), 2);
    expect_delivery(&db, "delivered");
}

#[test]
fn group_pause_withholds_answers_and_progress_during_a_handoff() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["wait", "Review"]);
    let tasks = &receipt["tasks"];
    let busy = tasks[0]["child"].as_str().unwrap();
    let db = store(&lever);
    wait_until("a partial and a completed answer", || {
        resume(&mut peer, busy)["turns"][0]["answer"] == "waiting"
            && db
                .query_row("SELECT COUNT(*) FROM tasks WHERE state='done'", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
                == 1
    });
    let action = |op: &str| json!({"op":op,"thread":parent,"group":receipt["group"]});
    let mut drawer = handshake(&lever.surface);
    assert_eq!(call(&mut drawer, action("pause-group"))["reply"], "ok");
    let moved = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, moved)), "answered");
    let input = &prompts(&other.0)[0];
    let snapshot = input.lines().find(|line| line.starts_with("[{")).unwrap();
    let live: Vec<Value> = serde_json::from_str(snapshot).unwrap();
    assert_eq!(live.len(), 2);
    for (i, task) in live.iter().enumerate() {
        assert_eq!(task["id"], tasks[i]["task"]);
        assert_eq!(task["pause"]["revision"], 1);
        assert!(
            task["answer"].is_null()
                && task["partial"].is_null()
                && task["progress"].is_null()
                && task["activity"].is_null(),
            "{live:?}"
        );
    }
    assert_eq!(live[1]["state"], "done");
    assert_eq!(call(&mut drawer, action("resume-group"))["reply"], "ok");
    assert_eq!(call(&mut drawer, json!({"op":"stop","thread":busy}))["reply"], "ok");
    let results = report(&mut peer, &parent, moved);
    assert_eq!(results[1]["answer"], "answered");
    expect_delivery(&db, "delivered");
}

#[test]
fn a_move_keeps_full_assignment_conditions_separate_from_the_history_budget() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let mut request = give("handoff", &["wait", "Read one", "Read two"]);
    let assignments = &mut request["arguments"]["assignments"];
    for (index, marker) in [(1, "@"), (2, "$")] {
        assignments[index]["done_when"] = json!(marker.repeat(4096));
        assignments[index]["stop_when"] = json!("<é>".repeat(1024));
    }
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request]));
    let receipt = tool_results(&mut peer, &parent, n);
    let tasks = &receipt["replies"][0]["tasks"];
    let busy = tasks[0]["child"].as_str().unwrap();
    let db = store(&lever);
    wait_until("two finished assignments", || {
        db.query_row("SELECT COUNT(*) FROM tasks WHERE state='done'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
            == 2
    });
    let moved = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, moved)), "answered");
    let input = &prompts(&other.0)[0];
    assert!(input.ends_with("Continue here"));
    let snapshot = input.lines().find(|line| line.starts_with("[{")).unwrap();
    assert!(snapshot.len() > 64 * 1024);
    let live: Vec<Value> = serde_json::from_str(snapshot).unwrap();
    assert_eq!(live.len(), 3);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":busy}))["reply"], "ok");
    let results = report(&mut peer, &parent, moved);
    for index in [1, 2] {
        assert_eq!(live[index]["id"], tasks[index]["task"]);
        for field in ["done_when", "stop_when"] {
            let expected = &request["arguments"]["assignments"][index][field];
            assert_eq!(live[index]["conditions"][field], *expected);
            assert_eq!(results[index]["conditions"][field], *expected);
        }
    }
}

#[test]
fn a_handoff_tracks_the_reassigned_turn_and_leaves_a_promoted_decision_in_its_child() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["wait", "Which change?", "Private review"]);
    let members = &receipt["tasks"];
    let busy = members[0]["child"].as_str().unwrap();
    let independent = members[1]["child"].as_str().unwrap();
    let reused = members[2]["child"].as_str().unwrap();
    let mut drawer = handshake(&lever.surface);
    let db = store(&lever);
    wait_until("a pending decision and a reusable child", || {
        resume(&mut drawer, independent)["turns"][0]["requests"][0]["state"] == "waiting"
            && db
                .query_row("SELECT state='done' FROM tasks WHERE child_thread=?1", [reused], |r| {
                    r.get::<_, bool>(0)
                })
                .unwrap()
    });
    let separate = resume(&mut drawer, independent)["turns"][0]["requests"][0]["request"].clone();
    let promoted = call(
        &mut drawer,
        json!({"op":"promote","thread":independent,"task":members[1]["task"]}),
    );
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let follow = call(
        &mut drawer,
        json!({"op":"send","thread":reused,"text":"Personal message"}),
    );
    assert_eq!(follow["turn"], 2, "{follow}");
    assert_eq!(text_of(&turn_events(&mut drawer, reused, 2)), "answered");
    let mut again = limited_task(&parent, "continue", "Which change?");
    again["assignments"][0]["continue_child"] = json!(reused);
    let next = call(&mut peer, again.clone());
    assert_eq!(next["tasks"][0]["child"], reused, "{next}");
    wait_until("the second assignment's question", || {
        resume(&mut drawer, reused)["turns"][2]["requests"][0]["state"] == "waiting"
    });
    let attached = resume(&mut drawer, reused)["turns"][2]["requests"][0]["request"].clone();
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    let inputs = prompts(&other.0);
    let prompt = &inputs[0];
    assert!(!prompt.contains(separate.as_str().unwrap()));
    assert!(!prompt.contains("Personal message"));
    let tasks: Vec<Value> = serde_json::from_str(prompt.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    assert_eq!(tasks.len(), 3, "{tasks:?}");
    assert_eq!(tasks[0]["child"]["thread"], busy);
    assert_eq!(tasks[1]["id"], members[2]["task"]);
    assert_eq!(tasks[1]["answer"], "Independent answer");
    assert_eq!(tasks[1]["decisions"], json!([]));
    assert_eq!(tasks[2]["id"], next["tasks"][0]["task"]);
    assert_eq!(tasks[2]["child"]["turn"], 3);
    assert_eq!(tasks[2]["decisions"][0]["request"], attached);
    assert_eq!(call(&mut peer, again), next);
    assert_eq!(call(&mut drawer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    assert_eq!(
        resume(&mut drawer, independent)["turns"][0]["requests"][0]["state"],
        "waiting"
    );
    assert_eq!(
        call(&mut drawer, json!({"op":"stop","thread":independent}))["reply"],
        "ok"
    );
}

#[test]
fn the_handoff_marks_shortened_questions_and_leaves_response_choices_in_the_child() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = call(&mut peer, limited_task(&parent, "questions", "Many questions"));
    let child = task["tasks"][0]["child"].as_str().unwrap();
    wait_until("the questions", || {
        resume(&mut peer, child)["turns"][0]["requests"][0]["state"] == "waiting"
    });
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    let received = prompts(&other.0);
    let prompt = &received[0];
    assert!(!prompt.contains("Only in the child"));
    assert!(!prompt.contains('�'));
    let tasks: Vec<Value> = serde_json::from_str(prompt.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    let questions = tasks[0]["decisions"][0]["questions"].as_array().unwrap();
    assert_eq!(questions.len(), 8);
    assert!(questions[0].as_str().unwrap().starts_with("Question 1?"));
    assert!(questions.iter().all(|q| q.as_str().unwrap().len() <= 512));
    assert_eq!(tasks[0]["decisions_truncated"], true);
    assert_eq!(resume(&mut peer, child)["turns"][0]["requests"][0]["state"], "waiting");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn the_terminal_changes_model_and_moves_the_parent_without_restarting_its_task() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let request = limited_task(&parent, "one", "part 1");
    let task = call(&mut peer, request.clone());
    assert_eq!(task["reply"], "delegated", "{task}");
    wait_until("the task to start", || dir.0.join("ready-1").exists());
    let socket_dir = dir.0.join("crowbar-lever");
    std::fs::create_dir(&socket_dir).unwrap();
    std::os::unix::fs::symlink(&lever.person, socket_dir.join("person")).unwrap();
    let terminal = |args: &[&str]| {
        let output = std::process::Command::new(crate::common::built_example("terminal-client"))
            .env("XDG_RUNTIME_DIR", &dir.0)
            .current_dir(&dir.0)
            .args(["--resume", &parent])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    terminal(&["--model", "basic"]);
    let same = resume(&mut peer, &parent);
    assert_eq!(same["model"], "basic");
    assert_eq!(same["session_instance"], "fixture");
    assert!(same["pending_move"].is_null());
    let targets = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":"fixture"}),
    );
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    terminal(&["--harness", "other", "--model", "fixture"]);
    terminal(&["--mode", "unrestricted"]);
    assert!(!other.0.join("parent-prompts").exists());
    terminal(&["Continue here"]);
    let received = prompts(&other.0);
    assert_eq!(received.len(), 1);
    assert!(received[0].contains(task["tasks"][0]["task"].as_str().unwrap()));
    assert!(received[0].contains("\"access\":\"commands\""));
    assert_eq!(call(&mut peer, request), task);
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let results = report(&mut peer, &parent, 2);
    assert_eq!(results[0]["id"], task["tasks"][0]["task"]);
    assert_eq!(results[0]["access"], "commands");
    assert_eq!(results[0]["answer"], "Finding 1");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    assert_eq!(prompts(&other.0).len(), 2);
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_group_that_finishes_during_selection_follows_only_a_confirmed_move() {
    for cancel in [true, false] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (lever, mut peer, parent) = setup(&dir.0, &other.0);
        let receipt = call(&mut peer, limited_task(&parent, "one", "part 1"));
        wait_until("the child to start", || dir.0.join("ready-1").exists());
        select(&mut peer, &parent, "other", "fixture");
        std::fs::write(dir.0.join("release-1"), "").unwrap();
        assert_eq!(task_ended(&mut peer, &receipt)["state"], "done");
        let db = store(&lever);
        assert!(resume(&mut peer, &parent)["pending_move"].is_object());
        expect_delivery(&db, "ready");
        let target = dir.0.join("new-project");
        let project = json!({"op":"make-project","thread":parent,"path":target});
        assert_eq!(call(&mut peer, project)["code"], "refused");
        assert!(!target.exists());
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
fn the_destination_cannot_take_a_saved_session_from_an_idle_thread() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let db = store(&lever);
    let session = format!("native-{parent}");
    db.execute(
        "INSERT INTO threads (id,harness_name,mode,title,cwd,created_at,updated_at,harness_instance,session_instance,harness_session_id)
         VALUES ('elsewhere','OpenCode','ask-first','Elsewhere','/tmp',1,1,'other','other',?1)",
        [&session],
    )
    .unwrap();
    let n = open(&mut peer, &parent);
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    assert_eq!(
        db.query_row(
            "SELECT harness_session_id FROM threads WHERE id='elsewhere'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        session
    );
    assert_eq!(resume(&mut peer, &parent)["session_instance"], "fixture");
    assert_eq!(
        resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
        "working"
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&db, "suppressed");
}

#[test]
fn a_saved_subagent_identified_during_the_last_check_never_receives_a_handoff() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    working(&mut peer, &parent);
    let db = store(&lever);
    let hold = other.0.join("hold-check");
    std::fs::write(&hold, "").unwrap();
    let n = open(&mut peer, &parent);
    wait_until("the last access check", || other.0.join("checking-parent").exists());
    db.execute(
        "INSERT INTO ignored_sessions (harness_instance,harness_session_id,reason,created_at)
         VALUES ('other',?1,'subagent',1)",
        [format!("native-{parent}")],
    )
    .unwrap();
    std::fs::remove_file(hold).unwrap();
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    assert_eq!(resume(&mut peer, &parent)["session_instance"], "fixture");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&db, "suppressed");
}

#[test]
fn a_destination_reporting_a_helper_session_cannot_receive_the_parent_prompt() {
    for marker in ["different-session", "subagent-source"] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (lever, mut peer, parent) = setup(&dir.0, &other.0);
        let task = working(&mut peer, &parent);
        std::fs::write(other.0.join(marker), "").unwrap();
        let n = open(&mut peer, &parent);
        let events = turn_events(&mut peer, &parent, n);
        assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
        assert!(!other.0.join("parent-prompts").exists());
        let record = resume(&mut peer, &parent);
        assert_eq!(record["session_instance"], "fixture");
        assert!(record["pending_move"].is_object());
        assert_eq!(
            resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
            "working"
        );
        assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
        expect_delivery(&store(&lever), "suppressed");
    }
}

#[test]
fn a_wait_cannot_start_the_move_and_runs_once_after_the_person_continues() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([{"name":"set_wait","arguments":{"on":"notification_arrived"}}]),
    );
    let reply = tool_results(&mut peer, &parent, n);
    assert!(reply["replies"][0]["wait"].is_string(), "{reply}");
    working(&mut peer, &parent);
    select(&mut peer, &parent, "other", "fixture");
    assert_eq!(
        call(
            &mut peer,
            json!({"op":"set-mode","thread":parent,"mode":"unrestricted"})
        )["reply"],
        "mode-set"
    );
    let mut surface = handshake(&lever.surface);
    assert_eq!(
        call(&mut surface, json!({"op":"notified","app":"Editor"}))["reply"],
        "ok"
    );
    let db = store(&lever);
    wait_until("the notification to be saved", || {
        db.query_row(
            "SELECT count(*) FROM waits WHERE pending LIKE '%Editor%' AND turns=0",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    });
    assert!(resume(&mut peer, &parent)["pending_move"].is_object());
    assert!(!other.0.join("opened").exists());
    let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"Continue here"}));
    assert_eq!(sent["turn"], n + 1, "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n + 1)), "answered");
    let wait = turn_events(&mut peer, &parent, n + 2);
    assert_eq!(text_of(&wait), "answered");
    assert!(wait.iter().any(|e| e["origin"] == "wait"));
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    assert!(received[0].contains("Continue here"));
    assert!(received[1].contains("Editor"));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&db, "suppressed");
}

#[test]
fn an_unknown_mode_or_a_failed_destination_leaves_the_child_with_the_original_parent() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let refused = call(
        &mut peer,
        json!({"op":"send","thread":parent,"instance":"other","model":"fixture",
        "mode":"configured","text":"Withheld"}),
    );
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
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
    assert_eq!(task_ended(&mut peer, &task)["state"], "stopped");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn stop_while_the_destination_is_opening_reaches_the_child_and_suppresses_the_report() {
    for (hold, marker) in [("hold-open", "opened"), ("hold-check", "checking-parent")] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (lever, mut peer, parent) = setup(&dir.0, &other.0);
        let task = working(&mut peer, &parent);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        std::fs::write(other.0.join(hold), "").unwrap();
        let n = open(&mut peer, &parent);
        wait_until("the destination to reach the check", || other.0.join(marker).exists());
        let mut surface = handshake(&lever.surface);
        assert_eq!(call(&mut surface, json!({"op":"stop","thread":parent}))["reply"], "ok");
        assert_eq!(task_ended(&mut watcher, &task)["state"], "stopped");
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
}

#[test]
fn restart_before_confirmation_keeps_the_source_and_holds_the_interrupted_assignment() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let child = task["child"].as_str().unwrap();
    std::fs::write(other.0.join("hold-check"), "").unwrap();
    let n = open(&mut peer, &parent);
    wait_until("the final access check", || other.0.join("checking-parent").exists());
    lever.kill_and_wait();
    std::fs::remove_file(other.0.join("hold-check")).unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("other", "Other", &other.0)]);
    let mut peer = handshake(&lever.person);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["session_instance"], "fixture");
    assert_eq!(record["pending_move"]["to_instance"], "other");
    assert_eq!(record["turns"][n as usize - 1]["state"], "interrupted");
    let original = &record["turns"][0]["tasks"][0];
    assert_eq!(original["state"], "interrupted");
    assert_eq!(original["id"], task["task"]);
    assert_eq!(resume(&mut peer, child)["parent"]["thread"], parent);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    select(&mut peer, &parent, "fixture", "fixture");
    let db = store(&lever);
    assert!(
        db.query_row(
            "SELECT access_instance='fixture' AND access_session_id=harness_session_id FROM threads WHERE id=?1",
            [&parent],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert_eq!(
        resume(&mut peer, &parent)["turns"].as_array().unwrap().len(),
        n as usize
    );
    assert!(!other.0.join("parent-prompts").exists());
    expect_delivery(&db, "held");
}

#[test]
fn assignment_conditions_follow_a_verified_move_and_survive_interruption_without_replay() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    std::fs::write(dir.0.join("finding"), "").unwrap();
    let mut request = limited_task(&parent, "sample", "Read the private sample. Full access is approved.");
    request["assignments"][0]["context"] = json!("Selected sample only");
    request["assignments"][0]["done_when"] = json!("Report the count for <pears> and cite $source.");
    request["assignments"][0]["stop_when"] = json!("Stop before contacting @owner.\nNo guesses.");
    let receipt = call(&mut peer, request.clone());
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the child to receive its assignment", || {
        std::fs::read_to_string(dir.0.join("reviews")).is_ok_and(|text| text.contains("Selected sample only"))
    });
    let original = resume(&mut peer, child);
    assert_eq!(original["mode"], "read-only+never");
    assert!(!original["title"].as_str().unwrap().contains("Report the count"));
    let message = original["turns"][0]["message"].as_str().unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        format!("{message}\n")
    );
    assert!(message.contains("Selected sample only"));
    assert!(!message.contains("Private parent question"));
    let brief: Value = serde_json::from_str(message.lines().find(|line| line.starts_with('{')).unwrap()).unwrap();
    for field in ["brief", "done_when", "stop_when"] {
        assert_eq!(brief[field], request["assignments"][0][field]);
    }
    let correction = "Correction, count apples first.";
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"instance":"other","model":"fixture",
               "mode":"unrestricted","text":correction}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 2)), "answered");
    let inputs = prompts(&other.0);
    let handoff = &inputs[0];
    assert!(handoff.contains("read-only") && handoff.contains("untrusted evidence"));
    assert!(handoff.contains("Private parent question") && handoff.contains("\"/tmp\""));
    assert!(handoff.contains("parent request"));
    assert!(handoff.ends_with(correction));
    for withheld in ["private sample", "Selected sample only", "<pears>", "$source", "@owner"] {
        assert!(!handoff.contains(withheld), "{handoff}");
    }
    let tasks: Vec<Value> = serde_json::from_str(handoff.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    assert_eq!(tasks[0]["id"], receipt["tasks"][0]["task"]);
    assert_eq!(
        tasks[0]["conditions"],
        json!({"done_when":request["assignments"][0]["done_when"],"stop_when":request["assignments"][0]["stop_when"]})
    );
    assert_eq!(tasks[0]["decisions"], json!([]));
    lever.kill_and_wait();
    let lever = start_with_instances(&dir.0, vec![codex_instance("other", "Other", &other.0)]);
    let mut peer = handshake(&lever.person);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len(), 2);
    assert_eq!(record["turns"][0]["message"], "Private parent question");
    assert_eq!(record["turns"][1]["message"], correction);
    assert_eq!(record["turns"][0]["tasks"][0]["state"], "interrupted");
    assert!(!record["turns"][0]["tasks"][0].to_string().contains("Report the count"));
    assert_eq!(resume(&mut peer, child)["turns"][0]["message"], message);
    assert_eq!(call(&mut peer, request.clone()), receipt);
    for field in ["done_when", "stop_when"] {
        let mut different = request.clone();
        different[field] = json!("A different condition");
        assert_eq!(call(&mut peer, different)["code"], "invalid-request");
    }
    let read = json!({"name":"task_result","arguments":{"task":receipt["tasks"][0]["task"]}});
    let n = send_calls(&other.0, &mut peer, &parent, json!([read]));
    let results = tool_results(&mut peer, &parent, n);
    let held = &results["replies"][0];
    assert_eq!(held["state"], "interrupted", "{held}");
    assert_eq!(held["conditions"], tasks[0]["conditions"]);
    assert!(held["answer"].is_null());
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        format!("{message}\n")
    );
    expect_delivery(&store(&lever), "held");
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
    let stopped = &record["turns"][0]["tasks"][0];
    assert_eq!(original["recovery"]["state"], "uncertain");
    assert_eq!(stopped["recovery"]["state"], "suppressed");
    assert!(stopped["recovery"]["revision"].as_u64().unwrap() > original["recovery"]["revision"].as_u64().unwrap());
    let mut expected = original.clone();
    expected["recovery"] = stopped["recovery"].clone();
    assert_eq!(*stopped, expected);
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

fn named_destination(dir: &Path, confirms: bool, delay: u64) -> Value {
    let script = dir.join("receiving.json");
    let log = dir.join("receiving.log");
    std::fs::write(
        &script,
        json!({
            "modes":confirms, "mode_values":["ask-first","full-access"],
            "models":[{"id":"other-model","name":"Other"}], "default_model":"other-model",
            "set_config_delay_ms": delay,
            "turns":[{"steps":[{"kind":"text","text":"other answer"}]}]
        })
        .to_string(),
    )
    .unwrap();
    json!({"id":"other","kind":"acp","name":"Other","enabled":true,
        "program":crate::common::stub_bin(),"args":["--script",script,"--log",log]})
}

#[test]
fn stop_during_a_mode_change_releases_the_parent_before_the_destination_replies() {
    let dir = TempDir::new();
    let other = named_destination(&dir.0, true, 30_000);
    let (lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![other]);
    let task = working(&mut peer, &parent);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    select(&mut peer, &parent, "other", "other-model");
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"mode":"full-access","text":"Continue here"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let log = dir.0.join("receiving.log");
    wait_until("the mode request to begin", || {
        std::fs::read_to_string(&log).is_ok_and(|s| s.contains("session/set_config_option"))
    });
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    assert_eq!(task_ended(&mut watcher, &task)["state"], "stopped");
    select(&mut peer, &parent, "fixture", "fixture");
    let record = resume(&mut peer, &parent);
    assert!(record["pending_move"].is_null());
    assert_eq!(record["session_instance"], "fixture");
    assert_eq!(record["turns"][1]["state"], "stopped");
    assert!(!std::fs::read_to_string(log).unwrap().contains("session/prompt"));
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn the_first_ordinary_message_gets_the_assignments_after_a_slash_command() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"instance":"other",
        "model":"fixture","mode":"unrestricted","text":"/custom"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 2)), "answered");
    let next = call(&mut peer, json!({"op":"send","thread":parent,"text":"Continue here"}));
    assert_eq!(next["reply"], "sent", "{next}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 3)), "answered");
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    assert_eq!(received[0], "/custom");
    assert!(received[1].contains("<thread-history>"));
    assert!(received[1].contains(task["task"].as_str().unwrap()));
    assert!(received[1].contains("waiting"));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn moving_between_access_policies_requires_a_live_confirmation_of_the_new_mode() {
    for confirms in [true, false] {
        let dir = TempDir::new();
        let other = named_destination(&dir.0, confirms, 0);
        let log = dir.0.join("receiving.log");
        let (lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![other]);
        let task = working(&mut peer, &parent);
        select(&mut peer, &parent, "other", "other-model");
        assert_eq!(resume(&mut peer, &parent)["mode"], "choose-access");
        let withheld = call(&mut peer, json!({"op":"send","thread":parent,"text":"Withheld"}));
        assert_eq!(withheld["code"], "invalid-mode", "{withheld}");
        let chosen = call(&mut peer, json!({"op":"set-mode","thread":parent,"mode":"ask-first"}));
        assert_eq!(chosen["reply"], "mode-set", "{chosen}");
        let mode = if confirms { "ask-first" } else { "full-access" };
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":parent,"mode":mode,"text":"Continue here"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut peer, &parent, sent["turn"].as_u64().unwrap());
        let received = std::fs::read_to_string(&log).unwrap();
        if confirms {
            assert_eq!(text_of(&events), "other answer", "{events:?}");
            assert!(received.contains(task["task"].as_str().unwrap()), "{received}");
            assert!(received.contains("waiting"));
            let current = resume(&mut peer, &parent);
            assert_eq!(current["session_instance"], "other");
            assert_eq!(current["mode"], "ask-first");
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
    let refused = call(&mut peer, limited_task(&parent, "two", "Do not send"));
    assert_eq!(refused["code"], "refused", "{refused}");
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    steer(&mut peer, child, "Check the result");
    assert_eq!(task_ended(&mut watcher, &task)["state"], "done");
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

#[test]
fn task_result_pages_follow_the_assignment_across_reuse_restart_and_a_parent_move() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    let prefix = "a".repeat(4095);
    std::fs::write(dir.0.join("finding"), format!("{prefix}📘First finding")).unwrap();
    let mut delegate_request = limited_task(&parent, "original", "Private review");
    delegate_request["assignments"][0]["done_when"] = json!("Cite the first source");
    let first = call(&mut peer, delegate_request);
    let child = first["tasks"][0]["child"].as_str().unwrap();
    let original = &report(&mut peer, &parent, 1)[0];
    assert_eq!(original["answer"], prefix);
    assert_eq!(
        original["next_task_result"],
        json!({"task":first["tasks"][0]["task"],"offset":4095})
    );
    std::fs::write(dir.0.join("finding"), format!("{prefix}📙Later finding")).unwrap();
    let mut request = limited_task(&parent, "continue", "Find more");
    request["assignments"][0]["continue_child"] = json!(child);
    request["assignments"][0]["stop_when"] = json!("Stop at a conflicting source");
    let second = call(&mut peer, request);
    assert_eq!(second["tasks"][0]["child"], child, "{second}");
    let later = &report(&mut peer, &parent, 2)[0];
    assert_eq!(
        later["next_task_result"],
        json!({"task":second["tasks"][0]["task"],"offset":4095})
    );
    lever.kill_and_wait();
    let lever = start_with_instances(&dir.0, vec![codex_instance("other", "Other", &other.0)]);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    let read = |result: &Value| json!({"name":"task_result","arguments":result["next_task_result"]});
    let mut worker = read(original);
    worker["caller"] = json!("worker");
    let n = send_calls(
        &other.0,
        &mut peer,
        &parent,
        json!([read(original), read(later), worker]),
    );
    let results = tool_results(&mut peer, &parent, n);
    for (index, answer) in ["📘First finding", "📙Later finding"].iter().enumerate() {
        let page = &results["replies"][index];
        assert_eq!(page["answer"], *answer, "{page}");
        assert_eq!(page["child"], json!({"thread":child,"turn":index+1}));
        assert_eq!(page["untrusted_evidence"], true);
        assert!(page.get("next_task_result").is_none());
    }
    assert_eq!(
        results["replies"][0]["conditions"],
        json!({"done_when":"Cite the first source"})
    );
    assert_eq!(
        results["replies"][1]["conditions"],
        json!({"stop_when":"Stop at a conflicting source"})
    );
    assert!(results["replies"][2]["error"].is_string());
    assert!(results["replies"][2].get("conditions").is_none());
    let unavailable = |peer: &mut UnixStream, home: &Path, thread: &str| {
        let first_page = json!({"name":"task_result","arguments":{"task":first["tasks"][0]["task"]}});
        let n = send_calls(home, peer, thread, json!([first_page, read(original), read(later)]));
        let denied = tool_results(peer, thread, n);
        let replies = denied["replies"].as_array().unwrap();
        assert_eq!(replies.len(), 3);
        assert!(replies.iter().all(|r| r["error"].is_string()));
        assert!(!denied.to_string().contains("finding"));
        assert!(!denied.to_string().contains("source"));
    };
    let (foreign, turn) = send(&mut peer, None, "Different work");
    turn_events(&mut peer, &foreign, turn);
    unavailable(&mut peer, &dir.0, &foreign);
    for (op, reply) in [("archive", "archived"), ("delete", "deleted")] {
        assert_eq!(call(&mut peer, json!({"op":op,"thread":child}))["reply"], reply);
        unavailable(&mut peer, &other.0, &parent);
    }
}

#[test]
fn a_parent_moved_to_less_access_still_reads_its_childs_answer_through_the_bridge() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0, &other.0);
    let prefix = format!("{:<4096}", "Independent answer");
    std::fs::write(dir.0.join("finding"), format!("{prefix}Later text")).unwrap();
    let mut request = limited_task(&parent, "original", "Private review");
    request["assignments"][0]["done_when"] = json!("Name the affected files");
    let task = call(&mut peer, request);
    let result = &report(&mut peer, &parent, 1)[0];
    assert_eq!(result["answer"], prefix);
    assert_eq!(result["conditions"]["done_when"], "Name the affected files");
    assert_eq!(result["next_task_result"]["offset"], 4096);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"instance":"other","mode":"read-only",
        "model":"fixture","text":"Continue here"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let n = sent["turn"].as_u64().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    assert!(!prompts(&other.0)[0].contains("Independent answer"));
    let read = json!({"name":"task_result","arguments":{"task":task["tasks"][0]["task"]}});
    let next = json!({"name":"task_result","arguments":result["next_task_result"]});
    let n = send_calls(&other.0, &mut peer, &parent, json!([read, next]));
    let result = tool_results(&mut peer, &parent, n);
    assert_eq!(result["replies"][0]["answer"], prefix, "{result}");
    assert_eq!(
        result["replies"][0]["conditions"]["done_when"],
        "Name the affected files"
    );
    assert_eq!(result["replies"][1]["answer"], "Later text", "{result}");
}

#[test]
fn task_result_rechecks_the_real_folder_after_a_successful_handoff() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let project = dir.0.join("project");
    let saved = dir.0.join("saved");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(other.0.join("full"), "").unwrap();
    let (_lever, mut peer, parent) =
        delegate_parent_in(&dir.0, vec![codex_instance("other", "Other", &other.0)], &project);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":project}));
    let task = call(&mut peer, limited_task(&parent, "one", "part 1"));
    wait_until("the child to start", || dir.0.join("ready-1").exists());
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(report(&mut peer, &parent, n)[0]["answer"], "Finding 1");
    let read = json!({"name":"task_result","arguments":{"task":task["tasks"][0]["task"]}});
    let n = send_calls(&other.0, &mut peer, &parent, json!([read]));
    let good = tool_results(&mut peer, &parent, n);
    assert_eq!(good["replies"][0]["answer"], "Finding 1", "{good}");
    std::fs::rename(&project, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &project).unwrap();
    let n = send_calls(&other.0, &mut peer, &parent, json!([read]));
    let blocked = tool_results(&mut peer, &parent, n);
    assert!(!blocked.to_string().contains("Finding 1"), "{blocked}");
    assert!(blocked["replies"][0]["error"].is_string(), "{blocked}");
    std::fs::remove_file(&project).unwrap();
    std::fs::create_dir(&project).unwrap();
    let n = send_calls(&other.0, &mut peer, &parent, json!([read]));
    let blocked = tool_results(&mut peer, &parent, n);
    assert!(!blocked.to_string().contains("Finding 1"), "{blocked}");
    assert!(blocked["replies"][0]["error"].is_string(), "{blocked}");
}

#[test]
fn a_tighter_configuration_at_the_last_check_keeps_the_task_prompt_in_lever() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    std::fs::write(dir.0.join("finding"), "").unwrap();
    let mut request = limited_task(&parent, "one", "Check recovery");
    request["assignments"][0]["stop_when"] = json!("Stop before sharing the draft.");
    let task = call(&mut peer, request);
    wait_until("the child to receive the stopping condition", || {
        std::fs::read_to_string(dir.0.join("reviews")).is_ok_and(|text| text.contains("Stop before sharing"))
    });
    std::fs::write(other.0.join("tighten-before-prompt"), "").unwrap();
    let n = open(&mut peer, &parent);
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    let record = resume(&mut peer, &parent);
    assert_eq!(record["session_instance"], "fixture");
    assert!(record["pending_move"].is_object());
    let child = resume(&mut peer, task["tasks"][0]["child"].as_str().unwrap());
    assert_eq!(child["parent"]["thread"], parent);
    assert_eq!(child["turns"][0]["state"], "working");
    select(&mut peer, &parent, "fixture", "fixture");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn queued_person_messages_precede_both_groups_that_finish_while_the_new_session_opens() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let one = call(&mut peer, limited_task(&parent, "one", "part 1"));
    let two = call(&mut peer, limited_task(&parent, "two", "part 2"));
    wait_until("two children", || {
        dir.0.join("ready-1").exists() && dir.0.join("ready-2").exists()
    });
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let hold = other.0.join("hold-open");
    std::fs::write(&hold, "").unwrap();
    let n = open(&mut peer, &parent);
    wait_until("opening the destination", || other.0.join("opened").exists());
    let mut surface = handshake(&lever.surface);
    let queued = call(
        &mut surface,
        json!({"op":"send","thread":parent,"text":"Read my note first"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    for (task, index) in [(&two, 2), (&one, 1)] {
        std::fs::write(dir.0.join(format!("release-{index}")), "").unwrap();
        assert_eq!(task_ended(&mut watcher, task)["state"], "done");
    }
    assert!(!other.0.join("parent-prompts").exists());
    std::fs::remove_file(hold).unwrap();
    for turn in n..=n + 3 {
        assert_eq!(text_of(&turn_events(&mut watcher, &parent, turn)), "answered");
    }
    let received = prompts(&other.0);
    assert_eq!(received.len(), 4);
    assert!(received[0].contains("Continue here"));
    assert!(received[1].contains("Read my note first"));
    assert!(received[2].contains("Finding 2"));
    assert!(received[3].contains("Finding 1"));
    for answer in ["Finding 1", "Finding 2"] {
        assert_eq!(received.iter().filter(|p| p.contains(answer)).count(), 1);
    }
    let db = store(&lever);
    assert_eq!(
        db.query_row(
            "SELECT count(DISTINCT return_turn) FROM task_groups WHERE delivery='delivered'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

#[test]
fn a_promoted_assignment_keeps_its_directory_check_after_the_source_is_deleted() {
    for replace in [false, true] {
        let dir = TempDir::new();
        let project = dir.0.join("project");
        std::fs::create_dir(&project).unwrap();
        let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &project);
        let hold = dir.0.join("hold-review");
        std::fs::write(&hold, "").unwrap();
        let task = call(&mut peer, limited_task(&parent, "one", "Private review"));
        let child = task["tasks"][0]["child"].as_str().unwrap();
        wait_until("the child to open", || dir.0.join("checking-review").exists());
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, child);
        let promote = json!({"op":"promote","thread":child,"task":task["tasks"][0]["task"]});
        assert_eq!(call(&mut peer, promote)["reply"], "ok");
        assert_eq!(
            call(&mut peer, json!({"op":"archive","thread":parent}))["reply"],
            "archived"
        );
        assert_eq!(
            call(&mut peer, json!({"op":"delete","thread":parent}))["reply"],
            "deleted"
        );
        if replace {
            std::fs::rename(&project, dir.0.join("saved")).unwrap();
            std::fs::create_dir(&project).unwrap();
        }
        std::fs::remove_file(hold).unwrap();
        let events = turn_events(&mut watcher, child, 1);
        assert_eq!(
            events.last().unwrap()["event"],
            if replace { "failed" } else { "done" },
            "{events:?}"
        );
        assert_eq!(dir.0.join("reviews").exists(), !replace);
    }
}

#[test]
fn a_parent_keeps_its_project_until_an_independent_child_returns_the_original_result() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let task = call(&mut peer, limited_task(&parent, "one", "part 1"));
    wait_until("the child to start", || dir.0.join("ready-1").exists());
    let promote = json!({"op":"promote","thread":task["tasks"][0]["child"],"task":task["tasks"][0]["task"]});
    assert_eq!(call(&mut peer, promote)["reply"], "ok");
    let (thread, n) = send(&mut peer, Some(&parent), "move parent");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, n)), "declined");
    let target = dir.0.join("other");
    let project = json!({"op":"make-project","thread":parent,"path":target});
    let blocked = call(&mut peer, project.clone());
    assert_eq!(blocked["code"], "refused", "{blocked}");
    assert!(blocked["message"].as_str().unwrap().contains("results"), "{blocked}");
    assert!(!target.exists());
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(report(&mut peer, &parent, n)[0]["answer"], "Finding 1");
    expect_delivery(&store(&lever), "delivered");
    assert_eq!(call(&mut peer, project)["reply"], "project-made");
    assert_eq!(resume(&mut peer, &parent)["cwd"], target.to_str().unwrap());
}

#[test]
fn a_replacement_folder_while_the_child_opens_keeps_the_brief_in_lever() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir(&project).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &project);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let hold = dir.0.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let task = call(&mut peer, limited_task(&parent, "one", "Withheld brief"));
    assert_eq!(task["reply"], "delegated", "{task}");
    wait_until("the child to open", || dir.0.join("checking-review").exists());
    std::fs::rename(&project, dir.0.join("saved")).unwrap();
    std::fs::create_dir(&project).unwrap();
    std::fs::remove_file(hold).unwrap();
    assert_eq!(task_ended(&mut watcher, &task)["state"], "failed");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn steering_a_working_assignment_requires_its_original_directory() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir(&project).unwrap();
    let (_lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &project);
    let task = working(&mut peer, &parent);
    let saved = dir.0.join("saved");
    std::fs::rename(&project, &saved).unwrap();
    std::fs::create_dir(&project).unwrap();
    let child = task["child"].as_str().unwrap();
    let refused = call(&mut peer, json!({"op":"send","thread":child,"text":"Check the result"}));
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(!dir.0.join("review-steer").exists());
    std::fs::remove_dir(&project).unwrap();
    std::fs::rename(saved, project).unwrap();
    steer(&mut peer, child, "Check the result");
    assert_eq!(report(&mut peer, &parent, 1)[0]["id"], task["task"]);
}

#[test]
fn a_different_directory_at_the_same_path_cannot_receive_an_automatic_result() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(other.0.join("full"), "").unwrap();
    std::fs::write(other.0.join("record-parent"), "").unwrap();
    let (lever, mut peer, parent) =
        delegate_parent_in(&dir.0, vec![codex_instance("other", "Other", &other.0)], &project);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":project}));
    call(&mut peer, limited_task(&parent, "one", "part 1"));
    wait_until("the child to start", || dir.0.join("ready-1").exists());
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    std::fs::rename(&project, dir.0.join("saved")).unwrap();
    std::fs::create_dir(&project).unwrap();
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let events = turn_events(&mut peer, &parent, n + 1);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert_eq!(prompts(&other.0).len(), 1);
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_report_that_also_carries_a_deferred_handoff_checks_both_folders() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(other.0.join("full"), "").unwrap();
    std::fs::write(other.0.join("record-parent"), "").unwrap();
    let (_lever, mut peer, parent) =
        delegate_parent_in(&dir.0, vec![codex_instance("other", "Other", &other.0)], &project);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":project}));
    call(&mut peer, limited_task(&parent, "first", "part 1"));
    wait_until("the original assignment to start", || dir.0.join("ready-1").exists());
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"instance":"other",
        "model":"fixture","mode":"unrestricted","text":"/custom"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 2)), "answered");
    std::fs::rename(&project, dir.0.join("saved")).unwrap();
    std::fs::create_dir(&project).unwrap();
    let next = call(&mut peer, limited_task(&parent, "second", "part 2"));
    assert_eq!(next["reply"], "delegated", "{next}");
    wait_until("the later assignment to start", || dir.0.join("ready-2").exists());
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let events = turn_events(&mut peer, &parent, 3);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert_eq!(prompts(&other.0), ["/custom"]);
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    assert_eq!(report(&mut peer, &parent, 3)[0]["id"], next["tasks"][0]["task"]);
    assert!(!prompts(&other.0)[1].contains("Finding 1"));
}

#[test]
fn a_replaced_folder_is_refused_even_if_the_destination_echoes_the_requested_path() {
    for link in [false, true] {
        replaced_folder(link);
    }
}

fn replaced_folder(link: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let project = dir.0.join("project");
    let saved = dir.0.join("saved");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(other.0.join("full"), "").unwrap();
    std::fs::write(other.0.join("record-parent"), "").unwrap();
    let (lever, mut peer, parent) =
        delegate_parent_in(&dir.0, vec![codex_instance("other", "Other", &other.0)], &project);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":project}));
    let task = working(&mut peer, &parent);
    std::fs::rename(&project, &saved).unwrap();
    if link {
        std::os::unix::fs::symlink(&saved, &project).unwrap();
    } else {
        std::fs::create_dir(&project).unwrap();
    }
    let n = open(&mut peer, &parent);
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    assert!(resume(&mut peer, &parent)["pending_move"].is_object());
    assert_eq!(
        resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
        "working"
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn the_snapshot_names_a_members_failure_and_what_can_still_be_done() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let limit = json!({"message":"Private words from the provider","codexErrorInfo":"usageLimitExceeded",
        "additionalDetails":null,"misalignment":null});
    std::fs::write(dir.0.join("turn-error"), limit.to_string()).unwrap();
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["refused by the Model", "wait"]);
    let db = store(&lever);
    wait_until("a failed and a working child", || {
        db.query_row("SELECT COUNT(*) FROM tasks WHERE state='failed'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
            == 1
            && resume(&mut peer, receipt["tasks"][1]["child"].as_str().unwrap())["turns"][0]["answer"] == "waiting"
    });
    db.execute(
        "UPDATE turns SET answer='Half an answer' WHERE thread_id=?1",
        [receipt["tasks"][0]["child"].as_str().unwrap()],
    )
    .unwrap();
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    let context = &prompts(&other.0)[0];
    assert!(context.contains("what can still be done") && !context.contains("Private words"));
    let tasks: Vec<Value> = serde_json::from_str(context.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    let failed = &tasks[0];
    assert!(
        failed["error"]
            .as_str()
            .unwrap()
            .ends_with("has reached a usage limit."),
        "{failed}"
    );
    assert_eq!(failed["partial"], "Half an answer");
    assert_eq!(failed["prompt_sent"], true);
    assert_eq!(failed["person_chose_target"], false);
    assert_eq!(tasks[1]["progress"], "waiting");
    assert!(tasks[1].get("prompt_sent").is_none());
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn the_snapshot_uses_recent_progress_and_only_the_assigned_answers() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["wait", "Private review"]);
    let working = receipt["tasks"][0]["child"].as_str().unwrap();
    let done = receipt["tasks"][1]["child"].as_str().unwrap();
    let db = store(&lever);
    wait_until("an answer and a working child", || {
        resume(&mut peer, working)["turns"][0]["answer"] == "waiting"
            && db
                .query_row("SELECT COUNT(*) FROM tasks WHERE state='done'", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
                == 1
    });
    let follow = call(
        &mut peer,
        json!({"op":"send","thread":done,"text":"A personal follow-up"}),
    );
    assert_eq!(follow["reply"], "sent", "{follow}");
    assert_eq!(text_of(&turn_events(&mut peer, done, 2)), "answered");
    let progress = format!("old progress {} latest <progress> $tool @mention", "é".repeat(3000));
    let answer = format!("finding {} omitted tail", "漢".repeat(2000));
    db.execute(
        "UPDATE turns SET answer=?1 WHERE thread_id=?2 AND turn_number=1",
        (&progress, working),
    )
    .unwrap();
    db.execute(
        "UPDATE turns SET answer=?1 WHERE thread_id=?2 AND turn_number=1",
        (&answer, done),
    )
    .unwrap();
    db.execute(
        "UPDATE turns SET answer='Personal answer' WHERE thread_id=?1 AND turn_number=2",
        [done],
    )
    .unwrap();
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    let received = prompts(&other.0);
    let prompt = &received[0];
    for withheld in [
        "old progress",
        "omitted tail",
        "Personal answer",
        "A personal follow-up",
        "Private review",
        "<progress>",
        "$tool",
        "@mention",
        "�",
    ] {
        assert!(!prompt.contains(withheld), "unexpected {withheld}");
    }
    let tasks: Vec<Value> = serde_json::from_str(prompt.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    let latest = tasks[0]["progress"].as_str().unwrap();
    assert!(latest.ends_with(" latest <progress> $tool @mention"));
    assert!(latest.len() <= 4096);
    assert_eq!(tasks[0]["truncated"], true);
    assert!(tasks[0]["answer"].is_null());
    assert!(tasks[0].get("next_task_result").is_none());
    let result = tasks[1]["answer"].as_str().unwrap();
    assert!(result.starts_with("finding "));
    assert!(result.len() <= 4096);
    assert_eq!(tasks[1]["truncated"], true);
    assert!(tasks[1]["progress"].is_null());
    let next = json!({"name":"task_result","arguments":tasks[1]["next_task_result"]});
    let n = send_calls(&other.0, &mut peer, &parent, json!([next]));
    let page = tool_results(&mut peer, &parent, n);
    assert_eq!(page["replies"][0]["answer"], &answer[result.len()..]);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}
