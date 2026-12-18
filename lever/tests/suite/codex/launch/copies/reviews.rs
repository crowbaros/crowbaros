use super::*;
use std::path::PathBuf;

fn set_limits(peer: &mut UnixStream, old: &Value, new: &Value) {
    let saved = call(
        peer,
        json!({"op":"set-project-delegation","expected":old,"projects":new}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
}

fn target_status(peer: &mut UnixStream, parent: &str, instance: &str) -> String {
    let reply = call(peer, json!({"op":"review-targets","thread":parent,"instance":instance}));
    assert_eq!(reply["reply"], "review-targets", "{reply}");
    reply["targets"][0]["status"].as_str().unwrap().to_owned()
}

fn review_req(parent: &str, turn: u64, key: &str, instance: &str, brief: &str) -> Value {
    json!({
        "op": "review",
        "thread": parent,
        "turn": turn,
        "key": key,
        "instance": instance,
        "model": "fixture",
        "effort": "high",
        "brief": brief
    })
}

fn research_req(parent: &str, turn: u64, key: &str, instance: &str, brief: &str, reuse_child: Option<&str>) -> Value {
    let mut frame = json!({
        "op": "research",
        "thread": parent,
        "turn": turn,
        "key": key,
        "instance": instance,
        "model": "fixture",
        "effort": "high",
        "brief": brief
    });
    if let Some(child) = reuse_child {
        frame["reuse_child"] = json!(child);
    }
    frame
}

fn launch_copy_parent(
    dir: &Path,
    instances: Vec<Value>,
    shelf: &Path,
    root: &Path,
) -> (RunningLever, UnixStream, String, PathBuf) {
    fs::create_dir_all(shelf).unwrap();
    repo(root);
    fs::write(dir.join("full"), "").unwrap();
    let lever = start_with_instances(dir, instances);
    let mut peer = handshake(&lever.person);
    open(&mut peer, shelf);
    let project = open(&mut peer, root);
    let receipt = call(
        &mut peer,
        request(json!({
            "project": project,
            "request_id": "copy-parent",
            "instance": "fixture",
            "workspace": {"type": "copy", "branch": "edition"},
            "message": "Inspect the copy"
        })),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let parent = receipt["thread_id"].as_str().unwrap().to_owned();
    let path = PathBuf::from(receipt["copy_path"].as_str().unwrap());
    finished(&mut peer, &parent);
    (lever, peer, parent, path)
}

fn turn_done(peer: &mut UnixStream, thread: &str, turn: usize) -> Value {
    wait_until("the child turn to settle", || {
        resume(peer, thread)["turns"]
            .as_array()
            .and_then(|turns| turns.get(turn - 1))
            .is_some_and(|t| t["state"] != "working")
    });
    resume(peer, thread)["turns"][turn - 1].clone()
}

#[test]
fn review_and_research_assignment_and_targets_enforce_source_limits_and_copy_verification() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir(&desk).unwrap();
    let (_lever, mut peer, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
        "models"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"desk","cwd":path}))["reply"],
        "models"
    );

    let source_only = json!([{"folder": shelf, "allowed": ["fixture"]}]);
    set_limits(&mut peer, &json!([]), &source_only);
    assert_eq!(target_status(&mut peer, &parent, "fixture"), "available");
    assert_eq!(target_status(&mut peer, &parent, "desk"), "project-restricted");
    assert_eq!(
        call(&mut peer, review_req(&parent, 1, "rev-desk", "desk", "Check"))["code"],
        "refused"
    );
    assert_eq!(
        call(&mut peer, research_req(&parent, 1, "res-desk", "desk", "Check", None))["code"],
        "refused"
    );

    let delegate_desk = json!([{
        "name": "delegate",
        "arguments": {
            "key": "bridge-desk",
            "research": {},
            "assignments": [{
                "instance": "desk",
                "model": "fixture",
                "effort": "high",
                "brief": "Check through bridge"
            }]
        }
    }]);
    let n = send_calls(&dir.0, &mut peer, &parent, delegate_desk);
    assert!(
        tool_results(&mut peer, &parent, n)["replies"][0]["error"].is_string(),
        "bridge delegation should respect source limits"
    );

    let conflicting = json!([
        {"folder": shelf, "allowed": ["fixture"]},
        {"folder": path, "allowed": ["desk"]}
    ]);
    set_limits(&mut peer, &source_only, &conflicting);
    for instance in ["fixture", "desk"] {
        assert_eq!(target_status(&mut peer, &parent, instance), "project-restricted");
        assert_eq!(
            call(&mut peer, review_req(&parent, 1, "conflict", instance, "Check"))["code"],
            "refused"
        );
    }
    set_limits(&mut peer, &conflicting, &json!([]));

    git(&path, &["switch", "-c", "other"]);
    assert_eq!(target_status(&mut peer, &parent, "fixture"), "project-unavailable");
    assert_eq!(
        call(&mut peer, review_req(&parent, 1, "bad-branch", "fixture", "Check"))["code"],
        "refused"
    );
    assert_eq!(
        call(
            &mut peer,
            research_req(&parent, 1, "bad-branch-r", "fixture", "Check", None)
        )["code"],
        "refused"
    );
    git(&path, &["switch", "edition"]);

    let saved = dir.0.join("saved");
    for kind in ["source", "enclosing"] {
        let location = if kind == "source" { &root } else { &shelf };
        fs::rename(location, &saved).unwrap();
        fs::create_dir(location).unwrap();
        if kind == "enclosing" {
            fs::rename(saved.join("Book"), &root).unwrap();
        }
        assert_eq!(
            target_status(&mut peer, &parent, "fixture"),
            "project-unavailable",
            "{kind}"
        );
        assert_eq!(
            call(&mut peer, review_req(&parent, 1, kind, "fixture", "Check"))["code"],
            "refused",
            "{kind}"
        );
        assert_eq!(
            call(
                &mut peer,
                research_req(&parent, 1, &format!("{kind}-r"), "fixture", "Check", None)
            )["code"],
            "refused",
            "{kind}"
        );
        if kind == "enclosing" {
            fs::rename(&root, saved.join("Book")).unwrap();
        }
        fs::remove_dir(location).unwrap();
        fs::rename(&saved, location).unwrap();
    }
    assert_eq!(target_status(&mut peer, &parent, "fixture"), "available");
}

#[test]
fn review_and_research_first_prompt_withholds_when_source_limits_or_copy_change() {
    for (is_research, action) in [
        (false, "source-limit"),
        (true, "source-limit"),
        (false, "copy-limit"),
        (false, "branch"),
        (true, "branch"),
        (false, "source"),
        (false, "enclosing"),
        (false, "copy"),
    ] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        let desk = dir.0.join("desk");
        fs::create_dir(&desk).unwrap();
        let (_lever, mut peer, parent, path) =
            launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
        assert_eq!(
            call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
            "models"
        );
        fs::write(dir.0.join("hold-review"), "").unwrap();
        let req = if is_research {
            research_req(&parent, 1, "first", "fixture", "Do not send", None)
        } else {
            review_req(&parent, 1, "first", "fixture", "Do not send")
        };
        let accepted = call(&mut peer, req);
        assert_eq!(
            accepted["reply"],
            if is_research {
                "research-accepted"
            } else {
                "review-accepted"
            },
            "{action}: {accepted}"
        );
        let child = accepted["child"].as_str().unwrap().to_owned();
        wait_until("the review check to pause", || dir.0.join("checking-review").exists());
        let saved = dir.0.join("saved");
        match action {
            "source-limit" => set_limits(&mut peer, &json!([]), &json!([{"folder": shelf, "allowed": ["desk"]}])),
            "copy-limit" => set_limits(&mut peer, &json!([]), &json!([{"folder": path, "allowed": ["desk"]}])),
            "branch" => {
                git(&path, &["switch", "-c", "other"]);
            }
            _ => {
                let location = match action {
                    "copy" => &path,
                    "source" => &root,
                    _ => &shelf,
                };
                fs::rename(location, &saved).unwrap();
                fs::create_dir(location).unwrap();
                if action == "enclosing" {
                    fs::rename(saved.join("Book"), &root).unwrap();
                }
            }
        }
        fs::remove_file(dir.0.join("hold-review")).unwrap();
        let settled = turn_done(&mut peer, &child, 1);
        assert_eq!(settled["state"], "failed", "{is_research}/{action}: {settled}");
        assert!(
            !dir.0.join("reviews").exists(),
            "{is_research}/{action}: prompt should not have been sent"
        );
    }
}

#[test]
fn steering_a_review_or_research_child_in_a_managed_copy_checks_source_limits_and_copy() {
    for is_research in [false, true] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        let desk = dir.0.join("desk");
        fs::create_dir(&desk).unwrap();
        let (_lever, mut peer, parent, path) =
            launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
        assert_eq!(
            call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
            "models"
        );
        let req = if is_research {
            research_req(&parent, 1, "steer", "fixture", "wait", None)
        } else {
            review_req(&parent, 1, "steer", "fixture", "wait")
        };
        let accepted = call(&mut peer, req);
        assert_eq!(
            accepted["reply"],
            if is_research {
                "research-accepted"
            } else {
                "review-accepted"
            },
            "{accepted}"
        );
        let child = accepted["child"].as_str().unwrap().to_owned();
        wait_until("the child turn to be steerable", || {
            resume(&mut peer, &child)["turns"][0]["answer"] == "waiting"
        });

        let steer = json!({"op":"send","thread":child,"text":"Check the branch"});
        let restricted = json!([{"folder": shelf, "allowed": ["desk"]}]);
        set_limits(&mut peer, &json!([]), &restricted);
        let refused = call(&mut peer, steer.clone());
        assert_eq!(refused["code"], "refused", "{refused}");
        assert!(!dir.0.join("review-steer").exists());
        set_limits(&mut peer, &restricted, &json!([]));

        git(&path, &["switch", "-c", "other"]);
        let refused = call(&mut peer, steer.clone());
        assert_eq!(refused["code"], "refused", "{refused}");
        assert!(!dir.0.join("review-steer").exists());
        git(&path, &["switch", "edition"]);

        let saved = dir.0.join("saved");
        for kind in ["source", "enclosing"] {
            let location = if kind == "source" { &root } else { &shelf };
            fs::rename(location, &saved).unwrap();
            fs::create_dir(location).unwrap();
            if kind == "enclosing" {
                fs::rename(saved.join("Book"), &root).unwrap();
            }
            let refused = call(&mut peer, steer.clone());
            assert_eq!(refused["code"], "refused", "{kind}: {refused}");
            assert!(!dir.0.join("review-steer").exists());
            if kind == "enclosing" {
                fs::rename(&root, saved.join("Book")).unwrap();
            }
            fs::remove_dir(location).unwrap();
            fs::rename(&saved, location).unwrap();
        }

        let steered = call(&mut peer, steer);
        assert_eq!(steered["reply"], "steered", "{steered}");
        assert_eq!(
            fs::read_to_string(dir.0.join("review-steer")).unwrap(),
            "Check the branch"
        );
        let settled = turn_done(&mut peer, &child, 1);
        assert_eq!(settled["state"], "done", "{settled}");
        wait_until("the parent return turn to finish", || {
            resume(&mut peer, &parent)["turns"]
                .as_array()
                .is_some_and(|turns| turns.len() == 2 && turns[1]["state"] == "done")
        });
    }
}

#[test]
fn later_turns_recheck_reuse_and_promoted_children_keep_working_and_enforce_copy_checks() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
        "models"
    );

    let accepted = call(&mut peer, review_req(&parent, 1, "rev", "fixture", "First review"));
    assert_eq!(accepted["reply"], "review-accepted", "{accepted}");
    let rev_child = accepted["child"].as_str().unwrap().to_owned();
    let rev_task = accepted["task"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &rev_child, 1)["state"], "done");
    wait_until("the review return turn to finish", || {
        resume(&mut peer, &parent)["turns"]
            .as_array()
            .is_some_and(|turns| turns.len() == 2 && turns[1]["state"] == "done")
    });

    let sent = call(
        &mut peer,
        json!({"op":"send","thread":rev_child,"text":"Follow-up review"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], 2);
    assert_eq!(turn_done(&mut peer, &rev_child, 2)["state"], "done");

    let rechecked = call(
        &mut drawer,
        json!({"op":"recheck","thread":rev_child,"task":rev_task,"text":"Recheck the copy"}),
    );
    assert_eq!(rechecked["reply"], "sent", "{rechecked}");
    assert_eq!(rechecked["turn"], 3);
    assert_eq!(turn_done(&mut peer, &rev_child, 3)["state"], "done");

    git(&path, &["switch", "-c", "other"]);
    let bad_branch = call(&mut peer, json!({"op":"send","thread":rev_child,"text":"Wrong branch"}));
    assert_eq!(bad_branch["reply"], "error", "{bad_branch}");
    git(&path, &["switch", "edition"]);

    let restricted = json!([{"folder": shelf, "allowed": ["desk"]}]);
    set_limits(&mut peer, &json!([]), &restricted);
    let limited = call(&mut peer, json!({"op":"send","thread":rev_child,"text":"Disallowed"}));
    assert_eq!(limited["reply"], "sent", "{limited}");
    assert_eq!(limited["turn"], 4);
    assert_eq!(turn_done(&mut peer, &rev_child, 4)["state"], "failed");
    assert!(
        !fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Disallowed")
    );
    set_limits(&mut peer, &restricted, &json!([]));

    let res1 = call(
        &mut peer,
        research_req(&parent, 2, "res-1", "fixture", "First question", None),
    );
    assert_eq!(res1["reply"], "research-accepted", "{res1}");
    let res_child = res1["child"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &res_child, 1)["state"], "done");
    wait_until("the first research return to finish", || {
        resume(&mut peer, &parent)["turns"]
            .as_array()
            .is_some_and(|turns| turns.len() == 3 && turns[2]["state"] == "done")
    });

    let res2 = call(
        &mut peer,
        research_req(&parent, 3, "res-2", "fixture", "Second question", Some(&res_child)),
    );
    assert_eq!(res2["reply"], "research-accepted", "{res2}");
    let res2_task = res2["task"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &res_child, 2)["state"], "done");
    wait_until("the second research return to finish", || {
        resume(&mut peer, &parent)["turns"]
            .as_array()
            .is_some_and(|turns| turns.len() == 4 && turns[3]["state"] == "done")
    });

    let promoted = call(&mut peer, json!({"op":"promote","thread":res_child,"task":res2_task}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let t3 = call(
        &mut peer,
        json!({"op":"send","thread":res_child,"text":"After promote"}),
    );
    assert_eq!(t3["reply"], "sent", "{t3}");
    assert_eq!(t3["turn"], 3);
    assert_eq!(turn_done(&mut peer, &res_child, 3)["state"], "done");

    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":rev_child}))["reply"],
        "deleted"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"archive","thread":parent}))["reply"],
        "archived"
    );
    let removed = call(&mut peer, json!({"op":"delete","thread":parent}));
    assert_eq!(removed["reply"], "deleted", "{removed}");
    let t4 = call(
        &mut peer,
        json!({"op":"send","thread":res_child,"text":"After parent deleted"}),
    );
    assert_eq!(t4["reply"], "sent", "{t4}");
    assert_eq!(t4["turn"], 4);
    assert_eq!(turn_done(&mut peer, &res_child, 4)["state"], "done");

    git(&path, &["switch", "other"]);
    let bad_after_delete = call(
        &mut peer,
        json!({"op":"send","thread":res_child,"text":"Wrong branch after delete"}),
    );
    assert_eq!(bad_after_delete["reply"], "error", "{bad_after_delete}");
    git(&path, &["switch", "edition"]);

    set_limits(&mut peer, &json!([]), &restricted);
    let limited_after_delete = call(
        &mut peer,
        json!({"op":"send","thread":res_child,"text":"Blocked after delete"}),
    );
    assert_eq!(limited_after_delete["reply"], "sent", "{limited_after_delete}");
    assert_eq!(limited_after_delete["turn"], 5);
    assert_eq!(turn_done(&mut peer, &res_child, 5)["state"], "failed");
    assert!(
        !fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Blocked after delete")
    );
    set_limits(&mut peer, &restricted, &json!([]));

    fs::write(dir.0.join("hold-review"), "").unwrap();
    let t6 = call(&mut peer, json!({"op":"send","thread":res_child,"text":"Hold turn"}));
    assert_eq!(t6["reply"], "sent", "{t6}");
    assert_eq!(t6["turn"], 6);
    wait_until("the promoted review check to pause", || {
        dir.0.join("checking-review").exists()
    });
    let queued = call(
        &mut peer,
        json!({"op":"send","thread":res_child,"text":"Queued follow-up"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    fs::remove_file(dir.0.join("hold-review")).unwrap();
    assert_eq!(turn_done(&mut peer, &res_child, 6)["state"], "done");
    assert_eq!(turn_done(&mut peer, &res_child, 7)["state"], "done");
    assert!(
        fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Queued follow-up")
    );
}
