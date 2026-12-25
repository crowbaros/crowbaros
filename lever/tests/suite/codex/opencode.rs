use super::*;
use crate::common::{alive, link_fixture, read_pid_file, wait_until};
use std::fs;

mod discussion;

const MODEL: &str = "opencode/example-free";

pub(super) fn instance(dir: &Path) -> Value {
    json!({"id":"work","kind":"opencode","name":"OpenCode","enabled":true,
        "free_hosted_models":true,"program":"fixture-opencode","config_dir":dir.join("normal"),"env":{"EXTRA":"ordinary","PATH":dir}})
}

pub(super) fn wait_for_version(dir: &Path, peer: &mut UnixStream) {
    let version = fs::read_to_string(dir.join("version")).unwrap_or_else(|_| "2.4.5".into());
    wait_until("OpenCode version", || {
        call(peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == "work" && i["version"] == version)
    });
}

fn setup(dir: &Path) -> (RunningLever, UnixStream, String) {
    link_fixture(dir, "fixture-opencode", "codex/opencode_stub.py");
    let (lever, mut peer, parent) = delegate_parent_with_instances(dir, vec![instance(dir)]);
    let catalog = call(&mut peer, json!({"op":"models","instance":"work","cwd":"/tmp"}));
    assert_eq!(catalog["models"][0]["id"], MODEL, "{catalog}");
    for model in [MODEL, "opencode/paid", "other/example-free"] {
        let choices = call(
            &mut peer,
            json!({"op":"efforts","instance":"work","model":model,"cwd":"/tmp"}),
        );
        assert_eq!(choices["reply"], "efforts", "{choices}");
    }
    wait_for_version(dir, &mut peer);
    let targets = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":"work"}),
    );
    assert_eq!(targets["parent_mode"], "unrestricted", "{targets}");
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    assert_eq!(targets["targets"][0]["read_only"]["access"], json!(["files-only"]));
    assert_eq!(
        targets["targets"][0]["read_only"]["models"],
        json!([{"id":MODEL,"efforts":["high"]}])
    );
    (lever, peer, parent)
}

fn request(parent: &str, key: &str) -> Value {
    json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":[
        {"instance":"work","model":MODEL,"effort":"high","brief":"Review fixture","access":"files-only"}]})
}

fn calls(dir: &Path) -> String {
    fs::read_to_string(dir.join("calls")).unwrap_or_default()
}

fn launch(peer: &mut UnixStream, parent: &str, key: &str) -> Value {
    let receipt = call(peer, request(parent, key));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt["tasks"][0].clone()
}

#[test]
fn opencode_side_works_in_its_parents_mode_in_a_session_of_its_own() {
    for mode in ["plan", "full-access"] {
        let dir = TempDir::new();
        fs::write(dir.0.join("case"), "side-parent").unwrap();
        let (lever, mut peer, _) = setup(&dir.0);
        crate::common::check_side_access(&lever, &mut peer, "work", MODEL, mode);
        assert!(!calls(&dir.0).contains("restricted"));
    }
}

#[test]
fn opencode_reassignment_loads_the_delegate_session_and_checks_the_policy_again() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0);
    let first = launch(&mut peer, &parent, "check");
    assert_eq!(task_ended(&mut peer, &first)["state"], "done");
    turn_events(&mut peer, &parent, 2);
    let mut next = request(&parent, "again");
    next["assignments"][0]["continue_child"] = first["child"].clone();
    next["assignments"][0]["brief"] = json!("Check the count");
    let receipt = call(&mut peer, next);
    assert_eq!(receipt["tasks"][0]["child"], first["child"], "{receipt}");
    let task = task_ended(&mut peer, &receipt);
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["access"], "files-only");
    assert_eq!(task["child"]["turn"], 2);
    let log = calls(&dir.0);
    for (name, count) in [
        ("session.create", 1),
        ("session.get", 1),
        ("/api/config", 2),
        ("Check the count", 1),
        ("run commands or change anything.", 2),
    ] {
        assert_eq!(log.matches(name).count(), count, "{log}");
    }
}

#[test]
fn opencode_limited_delegate_checks_the_saved_policy_again_and_denies_access_requests() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0);
    for (key, value) in [("model", "opencode/paid"), ("effort", "default")] {
        let mut invalid = request(&parent, key);
        invalid["assignments"][0][key] = json!(value);
        assert_eq!(call(&mut peer, invalid)["code"], "refused");
    }
    assert!(calls(&dir.0).is_empty());
    let receipt = launch(&mut peer, &parent, "review");
    let task = task_ended(&mut peer, &receipt);
    assert_eq!(task["state"], "done", "{task} {}", calls(&dir.0));
    let child = receipt["child"].as_str().unwrap();
    let record = resume(&mut peer, child);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["turns"][0]["requests"], json!([]));
    assert_eq!(record["turns"][0]["answer"], "Reviewed");
    for (turn, case) in [(2, "ok"), (3, "permission"), (4, "missing"), (5, "session")] {
        fs::write(dir.0.join("case"), case).unwrap();
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":child,"text":format!("/review Follow up {turn}")}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut peer, child, turn);
        assert_eq!(
            events.last().unwrap()["event"],
            if turn == 2 { "done" } else { "failed" },
            "{events:?}"
        );
    }
    let log = calls(&dir.0);
    for (item, count) in [
        ("/api/config", 5),
        ("/api/mcp", 5),
        ("session.create", 1),
        ("session.get", 4),
        ("denied", 2),
        ("Review fixture", 1),
        ("Follow up 2", 1),
        ("Follow up 3", 0),
        ("Follow up 4", 0),
        ("Follow up 5", 0),
        ("Private parent", 0),
    ] {
        assert_eq!(log.matches(item).count(), count, "{item} {log}");
    }
}

#[test]
fn a_newer_opencode_takes_a_limited_task_when_it_answers_every_check_and_gets_no_brief_when_it_does_not() {
    for version in ["2.6.7", "3.0.0"] {
        let dir = TempDir::new();
        fs::write(dir.0.join("version"), version).unwrap();
        let (_lever, mut peer, parent) = setup(&dir.0);
        let receipt = launch(&mut peer, &parent, "ok");
        assert_eq!(task_ended(&mut peer, &receipt)["state"], "done", "{version}");
        fs::write(dir.0.join("case"), "permission").unwrap();
        let receipt = launch(&mut peer, &parent, "changed");
        let task = task_ended(&mut peer, &receipt);
        assert_eq!(task["state"], "failed", "{version} {task}");
        assert!(
            task.to_string()
                .contains("An update to the harness can also cause this."),
            "{task}"
        );
        assert_eq!(calls(&dir.0).matches("Review fixture").count(), 1, "{version}");
    }
}

#[test]
fn opencode_limited_delegate_goes_on_when_only_the_list_of_choices_changes() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0);
    for when in ["early-refresh", "refresh"] {
        for (change, ends) in [
            ("", "done"),
            ("-model", "failed"),
            ("-gone", "failed"),
            ("-effort", "failed"),
            ("-mode-", "failed"),
            ("-other", "failed"),
        ] {
            let case = format!("{when}{change}");
            fs::write(dir.0.join("case"), &case).unwrap();
            let before = calls(&dir.0).matches("Review fixture").count();
            let receipt = launch(&mut peer, &parent, &case);
            let task = task_ended(&mut peer, &receipt);
            assert_eq!(task["state"], ends, "{case} {task}");
            let briefed = calls(&dir.0).matches("Review fixture").count() > before;
            assert_eq!(briefed, when == "refresh" || ends == "done", "{case}");
        }
    }
}

#[test]
fn opencode_limited_delegate_withholds_the_brief_when_any_check_fails() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0);
    for case in [
        "version",
        "project",
        "server",
        "permission",
        "folder",
        "model",
        "effort",
        "plan",
        "catalog",
        "low",
    ] {
        fs::write(dir.0.join("case"), case).unwrap();
        let receipt = launch(&mut peer, &parent, case);
        let task = task_ended(&mut peer, &receipt);
        assert_eq!(task["state"], "failed", "{case} {task}");
        assert!(!calls(&dir.0).contains("Review fixture"), "{case}");
    }
}

#[test]
fn opencode_limited_delegate_rechecks_delegation_after_opening_the_session() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    fs::write(dir.0.join("case"), "hold").unwrap();
    let receipt = launch(&mut peer, &parent, "policy");
    read_pid_file(&dir.0.join("checking"));
    let changed = call(
        &mut peer,
        json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["work"]}}),
    );
    assert_eq!(changed["reply"], "ok", "{changed}");
    fs::write(dir.0.join("release"), "").unwrap();
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "failed");
    assert!(!calls(&dir.0).contains("Review fixture"));
}

#[test]
fn opencode_limited_delegate_stops_the_check_and_the_active_prompt() {
    for case in ["hold", "wait"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = setup(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        fs::write(dir.0.join("case"), case).unwrap();
        let checking = dir.0.join("checking");
        let empty_marker = (case == "hold").then(|| fs::File::create(&checking).unwrap());
        let receipt = launch(&mut peer, &parent, case);
        let checker = if let Some(empty_marker) = empty_marker {
            let pid = read_pid_file(&checking);
            assert_eq!(empty_marker.metadata().unwrap().len(), 0);
            assert!(alive(pid));
            Some(pid)
        } else {
            wait_until("OpenCode review", || calls(&dir.0).contains("denied"));
            let reply = call(&mut peer, json!({"op":"send","thread":receipt["child"],"text":"Later"}));
            assert_eq!(reply["reply"], "queued", "{reply}");
            None
        };
        let stop = call(&mut peer, json!({"op":"stop","thread":receipt["child"]}));
        assert_eq!(stop["reply"], "ok", "{stop}");
        assert_eq!(task_ended(&mut watcher, &receipt)["state"], "stopped");
        if let Some(checker) = checker {
            let reply = call(&mut peer, json!({"op":"delete","thread":receipt["child"]}));
            assert_eq!(reply["reply"], "deleted", "{reply}");
            assert!(reply["warning"].is_null(), "{reply}");
            assert!(!alive(checker));
            assert!(
                !dir.0
                    .join("state/limited-homes")
                    .join(receipt["child"].as_str().unwrap())
                    .exists()
            );
            let pid = read_pid_file(&dir.0.join("pid"));
            wait_until("review process exit", || !alive(pid));
            assert!(!calls(&dir.0).contains("Review fixture"));
        } else {
            assert!(calls(&dir.0).contains("stop"));
            assert!(!calls(&dir.0).contains("Later"));
        }
    }
}

#[test]
fn opencode_limited_delegate_ends_on_a_helper_or_edit() {
    for case in ["helper", "edit", "orphan", "nested", "masked", "masked-update"] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = setup(&dir.0);
        fs::write(dir.0.join("case"), case).unwrap();
        let receipt = launch(&mut peer, &parent, "helper");
        assert_eq!(task_ended(&mut peer, &receipt)["state"], "failed", "{case}");
        let pid = read_pid_file(&dir.0.join("pid"));
        wait_until("review exit", || !alive(pid));
    }
}

#[test]
fn opencode_limited_delegate_deletes_the_private_session_after_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0);
    let receipt = launch(&mut peer, &parent, "delete");
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "done");
    lever.kill_and_wait();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), dir.0.join("settings.json").display().to_string()],
        &[("XDG_DATA_HOME", dir.0.join("other-data").to_str().unwrap())],
    );
    let mut peer = handshake(&lever.person);
    let child = receipt["child"].as_str().unwrap();
    let home = dir.0.join("state/limited-homes").join(child);
    assert!(home.join("saved").exists());
    let other = home.with_file_name("other");
    fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, home.join("link")).unwrap();
    let reply = call(&mut peer, json!({"op":"delete","thread":child}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    assert!(reply["warning"].is_null(), "{reply}");
    assert!(!home.exists());
    assert!(other.exists());
    assert!(!calls(&dir.0).contains("delete session"));
}

#[test]
fn opencode_limited_delegate_cleanup_refuses_a_redirected_home() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = setup(&dir.0);
    fs::write(dir.0.join("case"), "permission").unwrap();
    let receipt = launch(&mut peer, &parent, "redirect");
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "failed");
    let child = receipt["child"].as_str().unwrap();
    let homes = dir.0.join("state/limited-homes");
    let other = dir.0.join("elsewhere");
    fs::rename(&homes, &other).unwrap();
    std::os::unix::fs::symlink(&other, &homes).unwrap();
    let reply = call(&mut peer, json!({"op":"delete","thread":child}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    assert!(reply["warning"].is_string(), "{reply}");
    assert!(other.join(child).join("saved").exists());
}

fn restart_with_settings(dir: &Path, change: impl FnOnce(&mut Vec<Value>)) -> RunningLever {
    let path = dir.join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(settings["instances"].as_array_mut().unwrap());
    fs::write(&path, settings.to_string()).unwrap();
    RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &["--settings".into(), path.display().to_string()],
        &[("PATH", &format!("{}:/usr/bin:/bin", dir.display()))],
    )
}

#[test]
fn opencode_limited_delegate_followup_refuses_a_new_keyring_search_path_before_launch() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0);
    let receipt = launch(&mut peer, &parent, "first");
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "done");
    lever.kill_and_wait();
    fs::remove_file(dir.0.join("pid")).unwrap();
    let lever = restart_with_settings(&dir.0, |instances| {
        let work = instances.iter_mut().find(|i| i["id"] == "work").unwrap();
        work["env"].as_object_mut().unwrap().remove("PATH");
        work["sensitive_env"] = json!(["PATH"]);
    });
    let mut peer = handshake(&lever.person);
    let reply = call(
        &mut peer,
        json!({"op":"send","thread":receipt["child"],"text":"Withheld"}),
    );
    assert_eq!(reply["code"], "refused", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("absolute"), "{reply}");
    assert!(!dir.0.join("pid").exists());
    assert!(!calls(&dir.0).contains("Withheld"));
}

#[test]
fn opencode_limited_delegate_deletes_unverified_files_after_the_instance_is_removed() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0);
    fs::write(dir.0.join("case"), "permission").unwrap();
    let receipt = launch(&mut peer, &parent, "failed");
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "failed");
    let child = receipt["child"].as_str().unwrap();
    let home = dir.0.join("state/limited-homes").join(child);
    assert!(home.join("saved").exists());
    lever.kill_and_wait();
    let lever = restart_with_settings(&dir.0, |instances| instances.retain(|i| i["id"] != "work"));
    let mut peer = handshake(&lever.person);
    let reply = call(&mut peer, json!({"op":"delete","thread":child}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    assert!(reply["warning"].is_null(), "{reply}");
    assert!(!home.exists());
}

#[test]
fn opencode_limited_delegate_keeps_its_private_store_if_the_instance_changes_during_verification() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    fs::write(dir.0.join("case"), "hold").unwrap();
    let receipt = launch(&mut peer, &parent, "replace");
    read_pid_file(&dir.0.join("checking"));
    let path = dir.0.join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let instances = settings["instances"].as_array_mut().unwrap();
    *instances.iter_mut().find(|i| i["id"] == "work").unwrap() =
        codex_instance("work", "Replacement", &dir.0.join("other"));
    fs::write(&path, settings.to_string()).unwrap();
    wait_until("instance replaced", || {
        call(&mut peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == "work" && i["name"] == "Replacement")
    });
    fs::write(dir.0.join("release"), "").unwrap();
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "failed");
    assert!(!calls(&dir.0).contains("Review fixture"));
    let child = receipt["child"].as_str().unwrap();
    let home = dir.0.join("state/limited-homes").join(child);
    assert!(home.join("saved").exists());
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Withheld follow-up"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, child, 2);
    let failure = events.last().unwrap();
    assert_eq!(failure["event"], "failed", "{failure}");
    assert!(
        failure["message"].as_str().unwrap().contains("session’s store"),
        "{failure}"
    );
    let reply = call(&mut peer, json!({"op":"delete","thread":child}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    assert!(!home.exists(), "{reply}");
    assert!(reply["warning"].is_null(), "{reply}");
}

#[test]
fn opencode_promotion_keeps_a_queued_message_and_the_private_session_after_source_deletion() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0);
    fs::write(dir.0.join("case"), "hold").unwrap();
    let receipt = launch(&mut peer, &parent, "keep");
    let child = receipt["child"].as_str().unwrap();
    read_pid_file(&dir.0.join("checking"));
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, child);
    let queued = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Personal question"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let promoted = call(&mut peer, json!({"op":"promote","thread":child,"task":receipt["task"]}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    fs::write(dir.0.join("release"), "").unwrap();
    assert_eq!(text_of(&turn_events(&mut watcher, child, 1)), "Reviewed");
    assert_eq!(text_of(&turn_events(&mut watcher, child, 2)), "Reviewed");
    assert_eq!(calls(&dir.0).matches("Personal question").count(), 1);
    let home = dir.0.join("state/limited-homes").join(child);
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":parent}))["reply"],
        "deleted"
    );
    assert!(home.join("saved").exists());
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":child}))["reply"],
        "deleted"
    );
    assert!(!home.exists());
}

#[test]
fn opencode_delegate_that_only_reads_gives_work_on_and_answers_with_its_result() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let part = json!({"key":"part","assignments":[
        {"instance":"work","model":MODEL,"effort":"high","brief":"Review fixture"}]});
    fs::write(dir.0.join("part"), part.to_string()).unwrap();
    let mut request = request(&parent, "read");
    request["assignments"][0]["brief"] = json!("Give a part of this on");
    let receipt = call(&mut peer, request);
    let ended = task_ended(&mut watcher, &receipt);
    assert_eq!(ended["state"], "done", "{ended} {}", calls(&dir.0));
    assert_eq!(ended["child"]["turn"], 2, "{ended}");
    let reader = receipt["tasks"][0]["child"].as_str().unwrap();
    let given = call(&mut peer, json!({"op":"tasks","thread":reader}))["tasks"][0].clone();
    assert_eq!(
        (&given["access"], &given["state"]),
        (&json!("files-only"), &json!("done")),
        "{given}"
    );
    let report = resume(&mut peer, reader)["turns"][1]["message"].clone();
    assert!(report.as_str().unwrap().contains("Reviewed"), "{report}");
}
