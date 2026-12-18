use super::*;
use std::path::PathBuf;
use std::time::Duration;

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

fn delegate_call(key: &str, instance: &str, brief: &str, is_research: bool) -> Value {
    let mut arguments = json!({
        "key": key,
        "assignments": [{
            "instance": instance,
            "model": "fixture",
            "effort": "high",
            "brief": brief
        }]
    });
    if is_research {
        arguments["research"] = json!({});
    }
    json!({"name": "delegate", "arguments": arguments})
}

fn launch_copy_parent(
    dir: &Path,
    instances: Vec<Value>,
    shelf: &Path,
    root: &Path,
) -> (RunningLever, UnixStream, String, String, PathBuf) {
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
    (lever, peer, project, parent, path)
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

fn turn_count(peer: &mut UnixStream, thread: &str) -> usize {
    resume(peer, thread)["turns"].as_array().unwrap().len()
}

fn wait_parent_turns(peer: &mut UnixStream, parent: &str, expected: usize) {
    wait_until("the parent return turn to finish", || {
        resume(peer, parent)["turns"]
            .as_array()
            .is_some_and(|turns| turns.len() == expected && turns[expected - 1]["state"] == "done")
    });
}

fn swap_folder(saved: &Path, location: &Path, child: Option<&Path>) {
    fs::rename(location, saved).unwrap();
    fs::create_dir(location).unwrap();
    if let Some(child) = child {
        let name = child.file_name().unwrap();
        fs::rename(saved.join(name), child).unwrap();
    }
}

fn restore_folder(saved: &Path, location: &Path, child: Option<&Path>) {
    if let Some(child) = child {
        let name = child.file_name().unwrap();
        fs::rename(child, saved.join(name)).unwrap();
    }
    fs::remove_dir(location).unwrap();
    fs::rename(saved, location).unwrap();
}

fn folder_identity(path: &Path) -> Value {
    json!(crowbar_protocol::lever::DirectoryIdentity::from(
        &fs::metadata(path).unwrap()
    ))
}

#[test]
fn review_and_research_assignment_and_targets_enforce_source_limits_and_copy_verification() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir(&desk).unwrap();
    let (_lever, mut peer, _project, parent, path) =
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

    let restricted_calls = json!([
        delegate_call("bridge-rev-desk", "desk", "Review through bridge", false),
        delegate_call("bridge-res-desk", "desk", "Research through bridge", true)
    ]);
    let n = send_calls(&dir.0, &mut peer, &parent, restricted_calls);
    let replies = tool_results(&mut peer, &parent, n)["replies"].clone();
    for index in [0, 1] {
        let error = replies[index]["error"].as_str().unwrap_or_else(|| panic!("{replies}"));
        assert!(
            error.contains("this project does not allow delegation to this harness"),
            "{replies}"
        );
    }

    let mut parent_turns = n as usize;
    for (key, is_research) in [("bridge-rev-ok", false), ("bridge-res-ok", true)] {
        let m = send_calls(
            &dir.0,
            &mut peer,
            &parent,
            json!([delegate_call(key, "fixture", "Allowed through bridge", is_research)]),
        );
        let receipt = tool_results(&mut peer, &parent, m)["replies"][0].clone();
        let child = receipt["child"].as_str().unwrap_or_else(|| panic!("{receipt}"));
        assert_eq!(turn_done(&mut peer, child, 1)["state"], "done");
        parent_turns = m as usize + 1;
        wait_parent_turns(&mut peer, &parent, parent_turns);
    }

    let conflicting = json!([
        {"folder": shelf, "allowed": ["fixture"]},
        {"folder": path, "allowed": ["desk"]}
    ]);
    set_limits(&mut peer, &source_only, &conflicting);
    for instance in ["fixture", "desk"] {
        assert_eq!(target_status(&mut peer, &parent, instance), "project-restricted");
        assert_eq!(
            call(
                &mut peer,
                review_req(&parent, parent_turns as u64, "conflict", instance, "Check")
            )["code"],
            "refused"
        );
    }
    set_limits(&mut peer, &conflicting, &json!([]));

    git(&path, &["switch", "-c", "other"]);
    assert_eq!(target_status(&mut peer, &parent, "fixture"), "project-unavailable");
    assert_eq!(
        call(
            &mut peer,
            review_req(&parent, parent_turns as u64, "bad-branch", "fixture", "Check")
        )["code"],
        "refused"
    );
    assert_eq!(
        call(
            &mut peer,
            research_req(&parent, parent_turns as u64, "bad-branch-r", "fixture", "Check", None)
        )["code"],
        "refused"
    );
    git(&path, &["switch", "edition"]);

    let saved = dir.0.join("saved");
    for kind in ["source", "enclosing"] {
        let (location, child) = if kind == "source" {
            (root.as_path(), None)
        } else {
            (shelf.as_path(), Some(root.as_path()))
        };
        swap_folder(&saved, location, child);
        assert_eq!(
            target_status(&mut peer, &parent, "fixture"),
            "project-unavailable",
            "{kind}"
        );
        assert_eq!(
            call(
                &mut peer,
                review_req(&parent, parent_turns as u64, kind, "fixture", "Check")
            )["code"],
            "refused",
            "{kind}"
        );
        assert_eq!(
            call(
                &mut peer,
                research_req(
                    &parent,
                    parent_turns as u64,
                    &format!("{kind}-r"),
                    "fixture",
                    "Check",
                    None
                )
            )["code"],
            "refused",
            "{kind}"
        );
        restore_folder(&saved, location, child);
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
        let (_lever, mut peer, _project, parent, path) =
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
                let (location, nested) = match action {
                    "copy" => (path.as_path(), None),
                    "source" => (root.as_path(), None),
                    _ => (shelf.as_path(), Some(root.as_path())),
                };
                swap_folder(&saved, location, nested);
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
        let (_lever, mut peer, _project, parent, path) =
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
        for folder in [&shelf, &path] {
            let restricted = json!([{"folder": folder, "allowed": ["desk"]}]);
            set_limits(&mut peer, &json!([]), &restricted);
            let refused = call(&mut peer, steer.clone());
            assert_eq!(refused["code"], "refused", "{refused}");
            assert!(!dir.0.join("review-steer").exists());
            set_limits(&mut peer, &restricted, &json!([]));
        }

        git(&path, &["switch", "-c", "other"]);
        let refused = call(&mut peer, steer.clone());
        assert_eq!(refused["code"], "refused", "{refused}");
        assert!(!dir.0.join("review-steer").exists());
        git(&path, &["switch", "edition"]);

        let saved = dir.0.join("saved");
        for kind in ["copy", "source", "enclosing"] {
            let (location, nested) = match kind {
                "copy" => (path.as_path(), None),
                "source" => (root.as_path(), None),
                _ => (shelf.as_path(), Some(root.as_path())),
            };
            swap_folder(&saved, location, nested);
            let refused = call(&mut peer, steer.clone());
            assert_eq!(refused["code"], "refused", "{kind}: {refused}");
            assert!(!dir.0.join("review-steer").exists());
            restore_folder(&saved, location, nested);
        }

        let steered = call(&mut peer, steer);
        assert_eq!(steered["reply"], "steered", "{steered}");
        assert_eq!(
            fs::read_to_string(dir.0.join("review-steer")).unwrap(),
            "Check the branch"
        );
        let settled = turn_done(&mut peer, &child, 1);
        assert_eq!(settled["state"], "done", "{settled}");
        wait_parent_turns(&mut peer, &parent, 2);
    }
}

#[test]
fn later_turns_recheck_and_reuse_enforce_copy_checks_and_limits() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, _project, parent, path) =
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
    wait_parent_turns(&mut peer, &parent, 2);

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
    assert_eq!(bad_branch["code"], "project-error", "{bad_branch}");
    assert_eq!(turn_count(&mut peer, &rev_child), 3);
    git(&path, &["switch", "edition"]);

    let saved = dir.0.join("saved");
    for kind in ["copy", "source", "enclosing"] {
        let (location, nested) = match kind {
            "copy" => (path.as_path(), None),
            "source" => (root.as_path(), None),
            _ => (shelf.as_path(), Some(root.as_path())),
        };
        swap_folder(&saved, location, nested);
        let refused = call(&mut peer, json!({"op":"send","thread":rev_child,"text":"Swapped"}));
        assert_eq!(refused["code"], "project-error", "{kind}: {refused}");
        assert_eq!(turn_count(&mut peer, &rev_child), 3);
        restore_folder(&saved, location, nested);
    }

    for (next_turn, (folder, label)) in (4usize..).zip([(&shelf, "Disallowed source"), (&path, "Disallowed copy")]) {
        let restricted = json!([{"folder": folder, "allowed": ["desk"]}]);
        set_limits(&mut peer, &json!([]), &restricted);
        let limited = call(&mut peer, json!({"op":"send","thread":rev_child,"text":label}));
        assert_eq!(limited["reply"], "sent", "{limited}");
        assert_eq!(limited["turn"], next_turn);
        assert_eq!(turn_done(&mut peer, &rev_child, next_turn)["state"], "failed");
        assert!(!fs::read_to_string(dir.0.join("reviews")).unwrap().contains(label));
        set_limits(&mut peer, &restricted, &json!([]));
    }

    let res1 = call(
        &mut peer,
        research_req(&parent, 2, "res-1", "fixture", "First question", None),
    );
    assert_eq!(res1["reply"], "research-accepted", "{res1}");
    let res_child = res1["child"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &res_child, 1)["state"], "done");
    wait_parent_turns(&mut peer, &parent, 3);

    let res2 = call(
        &mut peer,
        research_req(&parent, 3, "res-2", "fixture", "Second question", Some(&res_child)),
    );
    assert_eq!(res2["reply"], "research-accepted", "{res2}");
    assert_eq!(turn_done(&mut peer, &res_child, 2)["state"], "done");
    wait_parent_turns(&mut peer, &parent, 4);
}

#[test]
fn direct_threads_in_available_managed_copy_root_and_subfolder_enforce_limits_and_copy_checks() {
    for in_subfolder in [false, true] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        let desk = dir.0.join("desk");
        fs::create_dir_all(root.join("Notes")).unwrap();
        fs::create_dir(&desk).unwrap();
        repo(&root);
        fs::write(root.join("Notes/chapter"), "draft").unwrap();
        git(&root, &["add", "Notes/chapter"]);
        git(&root, &["commit", "-m", "notes"]);
        fs::write(dir.0.join("full"), "").unwrap();
        let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
        let mut peer = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        open(&mut peer, &shelf);
        let project = open(&mut peer, &root);
        let created = call(
            &mut peer,
            json!({"op":"create-project-copy","project":project,"key":"direct","branch":"edition"}),
        );
        assert_eq!(created["reply"], "project-copy", "{created}");
        let copy_root = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
        let cwd = if in_subfolder {
            copy_root.join("Notes")
        } else {
            copy_root.clone()
        };
        let parent = send_in_mode(&mut peer, &cwd, "unrestricted", "Inspect direct copy");
        assert!(resume(&mut peer, &parent).get("copy_id").is_none());
        call(&mut peer, json!({"op":"instances"}));
        assert_eq!(
            call(&mut peer, json!({"op":"models","instance":"fixture","cwd":cwd}))["reply"],
            "models"
        );
        assert_eq!(
            call(&mut peer, json!({"op":"models","instance":"desk","cwd":cwd}))["reply"],
            "models"
        );

        let before = resume(&mut peer, &parent);
        let side = call(
            &mut drawer,
            json!({
                "op": "ask-side",
                "draft_key": format!("{:032x}", if in_subfolder { 2 } else { 1 }),
                "text": "Ask in Side",
                "source": {
                    "thread": parent,
                    "instance": "fixture",
                    "cwd": cwd,
                    "model": before["model"],
                    "effort": before["effort"],
                    "project": Value::Null
                }
            }),
        );
        assert_eq!(side["code"], "refused", "{side}");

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

        git(&copy_root, &["switch", "-c", "other"]);
        assert_eq!(target_status(&mut peer, &parent, "fixture"), "project-unavailable");
        assert_eq!(
            call(&mut peer, review_req(&parent, 1, "bad-branch", "fixture", "Check"))["code"],
            "refused"
        );
        let bad_send = call(&mut peer, json!({"op":"send","thread":parent,"text":"Wrong branch"}));
        assert_eq!(bad_send["code"], "project-error", "{bad_send}");
        assert_eq!(turn_count(&mut peer, &parent), 1);
        git(&copy_root, &["switch", "edition"]);

        fs::write(dir.0.join("hold-review"), "").unwrap();
        let held = call(&mut peer, review_req(&parent, 1, "held", "fixture", "Do not send"));
        assert_eq!(held["reply"], "review-accepted", "{held}");
        let held_child = held["child"].as_str().unwrap().to_owned();
        wait_until("the direct copy review check to pause", || {
            dir.0.join("checking-review").exists()
        });
        let deny_fixture = json!([{"folder": shelf, "allowed": ["desk"]}]);
        set_limits(&mut peer, &source_only, &deny_fixture);
        fs::remove_file(dir.0.join("hold-review")).unwrap();
        assert_eq!(turn_done(&mut peer, &held_child, 1)["state"], "failed");
        assert!(!dir.0.join("reviews").exists());
        wait_parent_turns(&mut peer, &parent, 2);
        set_limits(&mut peer, &deny_fixture, &json!([]));

        let steerable = call(&mut peer, review_req(&parent, 2, "steer", "fixture", "wait"));
        assert_eq!(steerable["reply"], "review-accepted", "{steerable}");
        let child = steerable["child"].as_str().unwrap().to_owned();
        wait_until("the direct copy child turn to be steerable", || {
            resume(&mut peer, &child)["turns"][0]["answer"] == "waiting"
        });
        let steer = json!({"op":"send","thread":child,"text":"Steer direct copy"});
        set_limits(&mut peer, &json!([]), &deny_fixture);
        assert_eq!(call(&mut peer, steer.clone())["code"], "refused");
        assert!(!dir.0.join("review-steer").exists());
        set_limits(&mut peer, &deny_fixture, &json!([]));

        git(&copy_root, &["switch", "other"]);
        assert_eq!(call(&mut peer, steer.clone())["code"], "refused");
        assert!(!dir.0.join("review-steer").exists());
        git(&copy_root, &["switch", "edition"]);

        assert_eq!(call(&mut peer, steer)["reply"], "steered");
        assert_eq!(turn_done(&mut peer, &child, 1)["state"], "done");
        wait_parent_turns(&mut peer, &parent, 3);

        let moved = call(&mut peer, json!({"op":"make-project","thread":parent,"path":root}));
        assert_eq!(moved["reply"], "project-made", "{moved}");
        let after_move = call(&mut peer, json!({"op":"send","thread":child,"text":"Parent moved"}));
        assert_eq!(after_move["code"], "project-error", "{after_move}");
        assert_eq!(turn_count(&mut peer, &child), 1);
    }

    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir_all(&shelf).unwrap();
    fs::create_dir(&desk).unwrap();
    repo(&root);
    fs::write(dir.0.join("full"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let created = call(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"key":"alias","branch":"edition"}),
    );
    let copy_root = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
    let alias = dir.0.join("Alias");
    symlink(&copy_root, &alias).unwrap();
    let aliased = send_in_mode(&mut peer, &alias, "unrestricted", "Aliased direct copy");
    call(&mut peer, json!({"op":"instances"}));
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":alias}))["reply"],
        "models"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"desk","cwd":alias}))["reply"],
        "models"
    );
    set_limits(
        &mut peer,
        &json!([]),
        &json!([{"folder": shelf, "allowed": ["fixture"]}]),
    );
    assert_eq!(target_status(&mut peer, &aliased, "fixture"), "project-unavailable");
    assert_eq!(target_status(&mut peer, &aliased, "desk"), "project-unavailable");
    assert_eq!(
        call(&mut peer, review_req(&aliased, 1, "alias-rev", "desk", "Check"))["code"],
        "refused"
    );
    git(&copy_root, &["switch", "-c", "other"]);
    let aliased_branch_send = call(
        &mut peer,
        json!({"op":"send","thread":aliased,"text":"Aliased wrong branch"}),
    );
    assert_eq!(aliased_branch_send["code"], "project-error", "{aliased_branch_send}");
    assert_eq!(turn_count(&mut peer, &aliased), 1);
    git(&copy_root, &["switch", "edition"]);
    let aliased_send = call(
        &mut peer,
        json!({"op":"send","thread":aliased,"text":"Aliased followup"}),
    );
    assert_eq!(aliased_send["code"], "project-error", "{aliased_send}");
    assert_eq!(turn_count(&mut peer, &aliased), 1);
}

#[test]
fn direct_copy_trailing_slash_succeeds_and_parent_traversal_is_refused() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir_all(&shelf).unwrap();
    fs::create_dir(&desk).unwrap();
    repo(&root);
    fs::write(dir.0.join("full"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let created = call(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"key":"slash","branch":"edition"}),
    );
    let copy_root = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());

    let trailing = PathBuf::from(format!("{}/", copy_root.display()));
    let direct = send_in_mode(&mut peer, &trailing, "unrestricted", "Trailing slash start");
    call(&mut peer, json!({"op":"instances"}));
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":trailing}))["reply"],
        "models"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"desk","cwd":trailing}))["reply"],
        "models"
    );
    set_limits(
        &mut peer,
        &json!([]),
        &json!([{"folder": shelf, "allowed": ["fixture"]}]),
    );
    let followup = call(
        &mut peer,
        json!({"op":"send","thread":direct,"text":"Trailing slash followup"}),
    );
    assert_eq!(followup["reply"], "sent", "{followup}");
    assert_eq!(followup["turn"], 2);
    assert_eq!(turn_done(&mut peer, &direct, 2)["state"], "done");
    assert_eq!(target_status(&mut peer, &direct, "fixture"), "available");
    assert_eq!(target_status(&mut peer, &direct, "desk"), "project-restricted");
    let refused_desk = call(&mut peer, review_req(&direct, 2, "slash-desk", "desk", "Check"));
    assert_eq!(refused_desk["code"], "refused", "{refused_desk}");
    assert!(
        refused_desk["message"]
            .as_str()
            .unwrap_or_default()
            .contains("this project does not allow delegation to this harness"),
        "{refused_desk}"
    );

    let accepted = call(&mut peer, review_req(&direct, 2, "slash-fix", "fixture", "wait"));
    assert_eq!(accepted["reply"], "review-accepted", "{accepted}");
    let child = accepted["child"].as_str().unwrap().to_owned();
    wait_until("the trailing slash child turn to be steerable", || {
        resume(&mut peer, &child)["turns"][0]["answer"] == "waiting"
    });
    let steered = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Steer trailing slash"}),
    );
    assert_eq!(steered["reply"], "steered", "{steered}");
    assert_eq!(turn_done(&mut peer, &child, 1)["state"], "done");
    wait_parent_turns(&mut peer, &direct, 3);
    let child_followup = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Trailing slash child followup"}),
    );
    assert_eq!(child_followup["reply"], "sent", "{child_followup}");
    assert_eq!(child_followup["turn"], 2);
    assert_eq!(turn_done(&mut peer, &child, 2)["state"], "done");

    git(&copy_root, &["switch", "-c", "other"]);
    assert_eq!(target_status(&mut peer, &direct, "fixture"), "project-unavailable");
    assert_eq!(target_status(&mut peer, &direct, "desk"), "project-unavailable");
    let blocked = call(&mut peer, json!({"op":"send","thread":direct,"text":"Wrong branch"}));
    assert_eq!(blocked["code"], "project-error", "{blocked}");
    assert_eq!(turn_count(&mut peer, &direct), 3);
    git(&copy_root, &["switch", "edition"]);

    let resumed = call(&mut peer, json!({"op":"send","thread":direct,"text":"Back on edition"}));
    assert_eq!(resumed["reply"], "sent", "{resumed}");
    assert_eq!(resumed["turn"], 4);
    assert_eq!(turn_done(&mut peer, &direct, 4)["state"], "done");

    let traversal = copy_root
        .parent()
        .unwrap()
        .join("..")
        .join("copies")
        .join(copy_root.file_name().unwrap());
    let traversed = send_in_mode(&mut peer, &traversal, "unrestricted", "Traversed direct copy");
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":traversal}))["reply"],
        "models"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"desk","cwd":traversal}))["reply"],
        "models"
    );
    assert_eq!(target_status(&mut peer, &traversed, "fixture"), "project-unavailable");
    assert_eq!(target_status(&mut peer, &traversed, "desk"), "project-unavailable");
    assert_eq!(
        call(&mut peer, review_req(&traversed, 1, "trav-fix", "fixture", "Check"))["code"],
        "invalid-request"
    );
    assert_eq!(
        call(&mut peer, review_req(&traversed, 1, "trav-desk", "desk", "Check"))["code"],
        "invalid-request"
    );
    let blocked_send = call(
        &mut peer,
        json!({"op":"send","thread":traversed,"text":"Followup on traversal"}),
    );
    assert_eq!(blocked_send["reply"], "error", "{blocked_send}");
    assert_eq!(blocked_send["code"], "invalid-request", "{blocked_send}");
    assert_eq!(turn_count(&mut peer, &traversed), 1);

    let sibling_parent = copy_root.parent().unwrap().parent().unwrap().join("other");
    fs::create_dir_all(&sibling_parent).unwrap();
    let sibling = sibling_parent
        .join("..")
        .join("copies")
        .join(copy_root.file_name().unwrap());
    let sibling_thread = send_in_mode(&mut peer, &sibling, "unrestricted", "Sibling traversal direct copy");
    assert_eq!(
        target_status(&mut peer, &sibling_thread, "fixture"),
        "project-unavailable"
    );
    assert_eq!(target_status(&mut peer, &sibling_thread, "desk"), "project-unavailable");
    assert_eq!(
        call(&mut peer, review_req(&sibling_thread, 1, "sib-fix", "fixture", "Check"))["code"],
        "refused"
    );
    git(&copy_root, &["switch", "-c", "other-sibling"]);
    let sibling_branch_send = call(
        &mut peer,
        json!({"op":"send","thread":sibling_thread,"text":"Sibling wrong branch"}),
    );
    assert_eq!(sibling_branch_send["code"], "project-error", "{sibling_branch_send}");
    assert_eq!(turn_count(&mut peer, &sibling_thread), 1);
    git(&copy_root, &["switch", "edition"]);
    let sibling_send = call(
        &mut peer,
        json!({"op":"send","thread":sibling_thread,"text":"Sibling followup"}),
    );
    assert_eq!(sibling_send["code"], "project-error", "{sibling_send}");
    assert_eq!(turn_count(&mut peer, &sibling_thread), 1);
}

#[test]
fn parent_moved_out_of_copy_blocks_unpromoted_child_synchronously_while_promoted_child_keeps_copy_checks() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let edition = dir.0.join("Edition");
    let desk = dir.0.join("desk");
    fs::create_dir(&edition).unwrap();
    fs::create_dir(&desk).unwrap();
    let (mut lever, mut peer, project, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let destination = open(&mut peer, &edition);
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
        "models"
    );

    let attached = call(
        &mut peer,
        review_req(&parent, 1, "attached", "fixture", "Attached review"),
    );
    assert_eq!(attached["reply"], "review-accepted", "{attached}");
    let unpromoted = attached["child"].as_str().unwrap().to_owned();
    let unpromoted_task = attached["task"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &unpromoted, 1)["state"], "done");
    wait_parent_turns(&mut peer, &parent, 2);

    let independent = call(
        &mut peer,
        research_req(&parent, 2, "ind", "fixture", "Independent research", None),
    );
    assert_eq!(independent["reply"], "research-accepted", "{independent}");
    let promoted = independent["child"].as_str().unwrap().to_owned();
    let promoted_task = independent["task"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &promoted, 1)["state"], "done");
    wait_parent_turns(&mut peer, &parent, 3);

    assert_eq!(
        call(
            &mut peer,
            json!({"op":"promote","thread":promoted,"task":promoted_task})
        )["reply"],
        "ok"
    );

    let projects = call(&mut peer, json!({"op":"projects"}));
    let identities = |id: &str| {
        projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()["folder_identities"]
            .clone()
    };
    let moved = call(
        &mut peer,
        json!({
            "op": "move-to-project",
            "thread": parent,
            "turns": 3,
            "from": {"project": project, "cwd": path, "folder_identity": identities(&project)},
            "to": {"project": destination, "cwd": edition, "folder_identity": identities(&destination)[edition.to_str().unwrap()]}
        }),
    );
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    assert!(resume(&mut peer, &parent).get("copy_id").is_none());

    lever.kill_and_wait();
    let _ = fs::remove_file(dir.0.join("review-opened"));
    let restarted = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&restarted.person);
    let mut drawer = handshake(&restarted.surface);
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
        "models"
    );

    let denied_send = call(
        &mut peer,
        json!({"op":"send","thread":unpromoted,"text":"After parent moved"}),
    );
    assert_eq!(denied_send["code"], "project-error", "{denied_send}");
    assert_eq!(turn_count(&mut peer, &unpromoted), 1);

    let denied_recheck = call(
        &mut drawer,
        json!({"op":"recheck","thread":unpromoted,"task":unpromoted_task,"text":"Recheck after parent moved"}),
    );
    assert_eq!(denied_recheck["code"], "project-error", "{denied_recheck}");
    assert_eq!(turn_count(&mut peer, &unpromoted), 1);
    assert!(!dir.0.join("review-opened").exists());

    let ok_promoted = call(
        &mut peer,
        json!({"op":"send","thread":promoted,"text":"Continue after parent moved"}),
    );
    assert_eq!(ok_promoted["reply"], "sent", "{ok_promoted}");
    assert_eq!(ok_promoted["turn"], 2);
    assert_eq!(turn_done(&mut peer, &promoted, 2)["state"], "done");

    git(&path, &["switch", "-c", "other"]);
    let bad_branch = call(&mut peer, json!({"op":"send","thread":promoted,"text":"Wrong branch"}));
    assert_eq!(bad_branch["code"], "project-error", "{bad_branch}");
    assert_eq!(turn_count(&mut peer, &promoted), 2);
    git(&path, &["switch", "edition"]);

    let saved = dir.0.join("saved");
    swap_folder(&saved, &root, None);
    let bad_source = call(
        &mut peer,
        json!({"op":"send","thread":promoted,"text":"Swapped source"}),
    );
    assert_eq!(bad_source["code"], "project-error", "{bad_source}");
    assert_eq!(turn_count(&mut peer, &promoted), 2);
    restore_folder(&saved, &root, None);

    let restricted = json!([{"folder": shelf, "allowed": ["desk"]}]);
    set_limits(&mut peer, &json!([]), &restricted);
    let blocked = call(
        &mut peer,
        json!({"op":"send","thread":promoted,"text":"Blocked after move"}),
    );
    assert_eq!(blocked["reply"], "sent", "{blocked}");
    assert_eq!(blocked["turn"], 3);
    assert_eq!(turn_done(&mut peer, &promoted, 3)["state"], "failed");
    assert!(
        !fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Blocked after move")
    );
}

#[test]
fn queued_followups_reject_changed_copy_and_settle_cleanly_on_source_folder_recovery() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir(&desk).unwrap();
    let (_lever, mut peer, project, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    assert_eq!(
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}))["reply"],
        "models"
    );

    let res = call(&mut peer, research_req(&parent, 1, "res", "fixture", "First", None));
    assert_eq!(res["reply"], "research-accepted", "{res}");
    let child = res["child"].as_str().unwrap().to_owned();
    let task = res["task"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &child, 1)["state"], "done");
    wait_parent_turns(&mut peer, &parent, 2);
    assert_eq!(
        call(&mut peer, json!({"op":"promote","thread":child,"task":task}))["reply"],
        "ok"
    );

    fs::write(dir.0.join("hold-review"), "").unwrap();
    let t2 = call(&mut peer, json!({"op":"send","thread":child,"text":"Hold happy path"}));
    assert_eq!(t2["reply"], "sent", "{t2}");
    wait_until("the review check to pause", || dir.0.join("checking-review").exists());
    let queued = call(&mut peer, json!({"op":"send","thread":child,"text":"Queued happy"}));
    assert_eq!(queued["reply"], "queued", "{queued}");
    fs::remove_file(dir.0.join("hold-review")).unwrap();
    assert_eq!(turn_done(&mut peer, &child, 2)["state"], "done");
    assert_eq!(turn_done(&mut peer, &child, 3)["state"], "done");
    assert!(
        fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Queued happy")
    );

    let mut next_turn = 4usize;
    for kind in ["branch", "source"] {
        let _ = fs::remove_file(dir.0.join("checking-review"));
        fs::write(dir.0.join("hold-review"), "").unwrap();
        let held = call(&mut peer, json!({"op":"send","thread":child,"text":"Hold turn"}));
        assert_eq!(held["reply"], "sent", "{held}");
        assert_eq!(held["turn"], next_turn);
        wait_until("the review check to pause", || dir.0.join("checking-review").exists());
        let queued = call(
            &mut peer,
            json!({"op":"send","thread":child,"text":format!("Queued {kind}")}),
        );
        assert_eq!(queued["reply"], "queued", "{queued}");
        let queued_id = queued["queued"].as_str().unwrap().to_owned();
        let saved = dir.0.join("saved");
        if kind == "branch" {
            git(&path, &["switch", "-c", "other"]);
        } else {
            swap_folder(&saved, &root, None);
        }
        fs::remove_file(dir.0.join("hold-review")).unwrap();
        assert_eq!(turn_done(&mut peer, &child, next_turn)["state"], "failed");
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(turn_count(&mut peer, &child), next_turn);
        if kind == "branch" {
            git(&path, &["switch", "edition"]);
        } else {
            restore_folder(&saved, &root, None);
        }
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(turn_count(&mut peer, &child), next_turn);
        assert!(
            !fs::read_to_string(dir.0.join("reviews"))
                .unwrap()
                .contains(&format!("Queued {kind}"))
        );
        assert_eq!(
            call(&mut peer, json!({"op":"unqueue","thread":child,"queued":queued_id}))["reply"],
            "ok"
        );
        next_turn += 1;
    }

    let _ = fs::remove_file(dir.0.join("checking-review"));
    fs::write(dir.0.join("hold-review"), "").unwrap();
    let held = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Hold before recovery"}),
    );
    assert_eq!(held["reply"], "sent", "{held}");
    assert_eq!(held["turn"], next_turn);
    wait_until("the review check to pause", || dir.0.join("checking-review").exists());
    let queued = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Queued before recovery"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");

    let moved_source = dir.0.join("BookRecovered");
    fs::create_dir(&moved_source).unwrap();
    let root_id = folder_identity(&root);
    let moved_id = folder_identity(&moved_source);
    let recovered = call(
        &mut peer,
        json!({
            "op": "recover-project-folder",
            "project": project,
            "path": root,
            "identity": root_id,
            "action": {"kind": "change", "path": moved_source, "identity": moved_id}
        }),
    );
    assert_eq!(recovered["reply"], "project-saved", "{recovered}");
    assert_eq!(target_status(&mut peer, &parent, "fixture"), "project-unavailable");

    fs::remove_file(dir.0.join("hold-review")).unwrap();
    assert_eq!(turn_done(&mut peer, &child, next_turn)["state"], "failed");
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(turn_count(&mut peer, &child), next_turn);

    let restored = call(
        &mut peer,
        json!({
            "op": "recover-project-folder",
            "project": project,
            "path": moved_source,
            "identity": moved_id,
            "action": {"kind": "change", "path": root, "identity": root_id}
        }),
    );
    assert_eq!(restored["reply"], "project-saved", "{restored}");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(turn_count(&mut peer, &child), next_turn);
    assert!(
        !fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Queued before recovery")
    );
}

#[test]
fn fork_owned_copy_parent_and_removed_copy_row_enforce_copy_checks() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir_all(&shelf).unwrap();
    fs::create_dir(&desk).unwrap();
    repo(&root);
    fs::write(dir.0.join("full"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);

    let source = send_in_mode(&mut peer, &root, "unrestricted", "Origin");
    wait_for_project(&mut peer, &source, &project);
    let forked = call(&mut peer, json!({"op":"fork-thread","thread":source,"key":"edition"}));
    assert_eq!(forked["reply"], "forked", "{forked}");
    let fork_parent = forked["thread"].as_str().unwrap().to_owned();
    let created = call(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"key":"fork-copy","branch":"edition"}),
    );
    assert_eq!(created["reply"], "project-copy", "{created}");
    let copy_id = created["copy"]["id"].as_str().unwrap().to_owned();
    let path = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
    let chosen = call(
        &mut peer,
        json!({"op":"choose-fork-copy","thread":fork_parent,"project":project,"copy":copy_id,"original":false}),
    );
    assert_eq!(chosen["reply"], "fork-folder", "{chosen}");
    let first = call(
        &mut peer,
        json!({"op":"send","thread":fork_parent,"text":"Work in fork copy"}),
    );
    assert_eq!(first["reply"], "sent", "{first}");
    assert_eq!(turn_done(&mut peer, &fork_parent, 2)["state"], "done");
    call(&mut peer, json!({"op":"instances"}));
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
    assert_eq!(target_status(&mut peer, &fork_parent, "fixture"), "available");
    assert_eq!(target_status(&mut peer, &fork_parent, "desk"), "project-restricted");
    assert_eq!(
        call(&mut peer, review_req(&fork_parent, 2, "fork-desk", "desk", "Check"))["code"],
        "refused"
    );
    set_limits(&mut peer, &source_only, &json!([]));

    git(&path, &["switch", "-c", "other"]);
    assert_eq!(target_status(&mut peer, &fork_parent, "fixture"), "project-unavailable");
    assert_eq!(
        call(
            &mut peer,
            review_req(&fork_parent, 2, "fork-branch", "fixture", "Check")
        )["code"],
        "refused"
    );
    git(&path, &["switch", "edition"]);

    let accepted = call(
        &mut peer,
        review_req(&fork_parent, 2, "fork-rev", "fixture", "Review fork copy"),
    );
    assert_eq!(accepted["reply"], "review-accepted", "{accepted}");
    let child = accepted["child"].as_str().unwrap().to_owned();
    let task = accepted["task"].as_str().unwrap().to_owned();
    assert_eq!(turn_done(&mut peer, &child, 1)["state"], "done");
    wait_parent_turns(&mut peer, &fork_parent, 3);

    assert_eq!(
        call(&mut peer, json!({"op":"promote","thread":child,"task":task}))["reply"],
        "ok"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"archive","thread":fork_parent,"archived":true}))["reply"],
        "archived"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":fork_parent}))["reply"],
        "deleted"
    );

    let t2 = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"After fork parent deleted"}),
    );
    assert_eq!(t2["reply"], "sent", "{t2}");
    assert_eq!(t2["turn"], 2);
    assert_eq!(turn_done(&mut peer, &child, 2)["state"], "done");

    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    assert_eq!(
        db.execute("DELETE FROM project_copies WHERE id=?1", [&copy_id])
            .unwrap(),
        1
    );
    drop(db);

    let missing_row = call(&mut peer, json!({"op":"send","thread":child,"text":"Missing copy row"}));
    assert_eq!(missing_row["reply"], "error", "{missing_row}");
    assert_eq!(missing_row["code"], "invalid-request", "{missing_row}");
    assert_eq!(turn_count(&mut peer, &child), 2);
    assert!(
        !fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Missing copy row")
    );
}
