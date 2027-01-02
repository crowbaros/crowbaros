use super::*;
use crate::common::fake_root_helper::{Answer, FakeRootHelper};
use crate::common::{link_fixture, read_pid_file, wait_until};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::Duration;

const COPY: &str = "c-1a2B3c4D";
const TOOLS: [&str; 3] = ["system_copy_run", "system_copy_changes", "system_copy_apply"];

fn setup(dir: &Path) {
    let file = dir.join("crowbar");
    fs::write(&file, include_str!("system_copy_action.py")).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join("full"), "").unwrap();
    fs::write(dir.join("workspace"), "example").unwrap();
    fs::write(dir.join("limited-tools"), json!(TOOLS).to_string()).unwrap();
    let settings =
        json!({"version":SETTINGS_VERSION, "instances":[codex_instance("fixture","Fixture",dir)], "new_thread":{}});
    fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
}

fn launch(dir: &Path) -> (RunningLever, UnixStream) {
    let mut args = vec!["--settings".into(), dir.join("settings.json").display().to_string()];
    if dir.join("record-pids").exists() {
        args.extend(["--idle-timeout-ms".into(), "150".into()]);
    }
    let lever = RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &args,
        &[
            ("CROWBAR_BIN", dir.join("crowbar").to_str().unwrap()),
            (
                "CROWBAR_ROOT_HELPER_SOCKET",
                dir.join("root-helper.sock").to_str().unwrap(),
            ),
        ],
    );
    let mut peer = handshake(&lever.person);
    crate::claude_code::wait_for_instance_state(&mut peer, "fixture", "signed-in");
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    (lever, peer)
}

fn start(dir: &Path, tools: Value) -> (RunningLever, UnixStream, String) {
    setup(dir);
    fs::write(dir.join("tool-calls"), tools.to_string()).unwrap();
    let (lever, mut peer) = launch(dir);
    let (parent, turn) = send(&mut peer, None, "Private parent question");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "answered");
    (lever, peer, parent)
}

fn request(parent: &str) -> Value {
    let mut request = limited_task(parent, "experiment", "Use the review tools");
    let choice = &mut request["assignments"][0];
    choice["access"] = json!("parent");
    choice["workspace"] = json!({"type":"system_copy"});
    request
}

fn run() -> Value {
    json!({"name":"system_copy_run","arguments":{"id":COPY,"argv":["try-motd"]}})
}

fn apply() -> Value {
    json!({"name":"system_copy_apply","arguments":{"id":COPY,"paths":["/etc/motd"],"digest":"d".repeat(64)}})
}

fn yes() -> Answer {
    Answer::Begin(Box::new(Answer::Yes(
        json!({"record":"a-1a2b3c4d","changed":["/etc/motd"]}),
    )))
}

fn given(peer: &mut UnixStream, parent: &str) -> Value {
    let receipt = call(peer, request(parent));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let assigned = &receipt["tasks"][0];
    assert_eq!(assigned["access"], "commands", "{assigned}");
    assert_eq!(assigned["mode"], "read-only+never");
    assert_eq!(assigned["system_copy"]["owner"], assigned["child"]);
    assert_eq!(assigned["system_copy"]["state"], "preparing");
    assigned.clone()
}

fn row(peer: &mut UnixStream, parent: &str) -> Value {
    call(peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone()
}

fn watch_child(watcher: &mut UnixStream, task: &Value) {
    let copy = &task["system_copy"];
    read_until(watcher, |event| {
        event["event"] == "thread-changes"
            && event["threads"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["thread"] == copy["owner"] && row["parent"]["system_copy"] == *copy)
            })
    });
}

fn ended(peer: &mut UnixStream, parent: &str) -> Value {
    wait_until("the system experiment to finish", || {
        row(peer, parent)["ended"].is_number()
    });
    row(peer, parent)
}

fn replies(peer: &mut UnixStream, child: &str) -> Value {
    let record = resume(peer, child);
    serde_json::from_str(
        record["turns"][0]["answer"]
            .as_str()
            .unwrap_or_else(|| panic!("{record}")),
    )
    .unwrap()
}

#[test]
fn only_a_fresh_selection_from_the_owned_system_copy_can_reach_the_protected_ask() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), |_| yes());
    let tools = json!([
        {"name":"system_copy_run","arguments":{"id":"c-11111111","argv":["try-motd"]}},
        {"caller":"other","name":"system_copy_run","arguments":{"id":COPY,"argv":["try-motd"]}},
        {"name":"system_copy_discard","arguments":{"id":COPY}},
        {"name":"run_as_root","arguments":{"argv":["never"]}},
        run(), {"name":"system_copy_changes","arguments":{"id":COPY}}, apply()
    ]);
    let (_lever, mut peer, parent) = start(&dir.0, tools);
    let task = given(&mut peer, &parent);
    let child = task["child"].as_str().unwrap();
    let done = ended(&mut peer, &parent);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["system_copy"]["id"], COPY, "{done}");
    assert_eq!(done["system_copy"]["owner"], child);
    assert_eq!(done["system_copy"]["state"], "applied", "{done}");
    assert_eq!(
        done["system_copy"]["applied"],
        json!([{"record":"a-1a2b3c4d","changed":["/etc/motd"]}])
    );
    let answered = replies(&mut peer, child);
    let mut names = answered["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["system_copy_apply", "system_copy_changes", "system_copy_run"]);
    assert!(
        answered["replies"].as_array().unwrap()[..4]
            .iter()
            .all(|v| v["error"].is_string()),
        "{answered}"
    );
    assert_eq!(answered["replies"][4]["exit_status"], 0);
    assert_eq!(answered["replies"][5]["changes"].as_array().unwrap().len(), 2);
    assert_eq!(answered["replies"][6]["record"], "a-1a2b3c4d");
    let requests = root.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["thread_id"], child, "{requests:?}");
    let args = &requests[0]["act"]["args"];
    assert_eq!(args["delegated_copy"], COPY);
    assert_eq!(
        args["changes"],
        json!([{"path":"/etc/motd","before":{"mode":"0644","text":"welcome\n"},"after":{"mode":"0644","text":"hello\n"}}])
    );
    let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches("try-motd").count(), 1, "{calls}");
    assert_eq!(calls.matches("\"apply\"").count(), 2, "{calls}");
    let prompts = fs::read_to_string(dir.0.join("guides")).unwrap();
    assert!(
        prompts.contains(COPY) && prompts.contains("system_copy_run"),
        "{prompts}"
    );
}

#[test]
fn a_queued_experiment_gets_a_copy_only_when_its_own_child_starts() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    let mut group = request(&parent);
    group["report"] = json!("group");
    group["assignments"][0]["after"] = json!([1]);
    group["assignments"].as_array_mut().unwrap().insert(
        0,
        json!({
            "instance":"fixture","model":"fixture","effort":"high","brief":"part 1","access":"parent"
        }),
    );
    let receipt = call(&mut peer, group);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let waiting = &receipt["tasks"][1];
    assert_eq!(waiting["system_copy"]["state"], "waiting", "{receipt}");
    assert!(waiting["system_copy"]["owner"].is_null());
    wait_until("the prerequisite to start", || dir.0.join("ready-1").exists());
    assert!(!dir.0.join("copy-owner").exists());
    fs::write(dir.0.join("release-1"), "").unwrap();
    let mut task = Value::Null;
    wait_until("the second assignment to finish", || {
        task = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][1].clone();
        task["ended"].is_number()
    });
    assert_eq!(task["id"], waiting["task"]);
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["system_copy"]["id"], COPY);
    assert_eq!(task["system_copy"]["owner"], task["child"]["thread"]);
    assert_eq!(
        fs::read_to_string(dir.0.join("copy-owner")).unwrap(),
        task["child"]["thread"]
    );
    assert_eq!(fs::read_to_string(dir.0.join("in-copy")).unwrap(), "hello\n");
}

#[test]
fn a_system_copy_requires_a_fresh_local_assignment_and_stays_with_it() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    for key in ["files", "limited", "messages", "alternatives", "continue"] {
        let mut invalid = request(&parent);
        invalid["key"] = json!(key);
        match key {
            "files" => invalid["assignments"][0]["files"] = json!(["example.txt"]),
            "limited" => invalid["assignments"][0]["access"] = json!("commands"),
            "messages" => invalid["messages"] = json!(true),
            "alternatives" => {
                invalid["alternatives"] = json!(true);
                let second = invalid["assignments"][0].clone();
                invalid["assignments"].as_array_mut().unwrap().push(second);
            }
            _ => invalid["assignments"][0]["continue_child"] = json!("previous"),
        }
        let denied = call(&mut peer, invalid);
        assert_eq!(denied["code"], "invalid-request", "{key} {denied}");
    }
    assert!(!dir.0.join("calls").exists());
    let assigned = given(&mut peer, &parent);
    let done = ended(&mut peer, &parent);
    let child = &assigned["child"];
    let promoted = call(
        &mut peer,
        json!({"op":"promote","thread":child,"task":assigned["task"]}),
    );
    assert_eq!(promoted["code"], "refused", "{promoted}");
    let mut next = limited_task(&parent, "again", "Check the result");
    next["assignments"][0]["continue_child"] = child.clone();
    let denied = call(&mut peer, next);
    assert_eq!(denied["reply"], "error", "{denied}");
    assert_eq!(row(&mut peer, &parent)["system_copy"], done["system_copy"]);
    assert_eq!(
        resume(&mut peer, child.as_str().unwrap())["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_failed_child_start_never_opens_a_copy_or_sends_the_brief() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    fs::write(dir.0.join("exit-early"), "9").unwrap();
    let child = given(&mut peer, &parent)["child"].clone();
    let task = ended(&mut peer, &parent);
    assert_eq!(task["state"], "failed", "{task}");
    assert_eq!(task["system_copy"]["owner"], child);
    assert!(task["system_copy"]["id"].is_null());
    assert!(!dir.0.join("reviews").exists());
    assert!(!dir.0.join("calls").exists());
}

#[test]
fn failed_isolation_never_sends_the_brief_or_runs_the_requested_command() {
    for failure in ["no-copy", "foreign", "unavailable"] {
        let dir = TempDir::new();
        fs::write(dir.0.join(failure), "").unwrap();
        let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
        given(&mut peer, &parent);
        let task = ended(&mut peer, &parent);
        assert_eq!(task["state"], "failed", "{failure}: {task}");
        assert_eq!(task["system_copy"]["state"], "unavailable", "{task}");
        assert_eq!(task["system_copy"]["id"].is_string(), failure == "unavailable");
        assert!(!dir.0.join("in-copy").exists());
        assert!(!dir.0.join("reviews").exists());
    }
}

#[test]
fn a_discarded_copy_stops_the_experiment_while_a_bad_command_leaves_it_usable() {
    for missing in [true, false] {
        let dir = TempDir::new();
        let marker = if missing { "disappears" } else { "missing-command" };
        fs::write(dir.0.join(marker), "").unwrap();
        let (_lever, mut peer, parent) = start(&dir.0, json!([run(), run()]));
        let child = given(&mut peer, &parent)["child"].clone();
        let result = ended(&mut peer, &parent);
        let status = &result["system_copy"];
        assert_eq!(status["id"], COPY);
        assert_eq!(status["owner"], child);
        assert_eq!(status["state"], if missing { "missing" } else { "ready" }, "{result}");
        let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
        assert_eq!(calls.matches("try-motd").count(), if missing { 1 } else { 2 });
        assert_eq!(calls.matches("\"create\"").count(), 1);
        assert_eq!(dir.0.join("in-copy").exists(), !missing);
    }
}

#[test]
fn the_helper_never_gets_an_unprepared_or_substituted_selection() {
    for failure in ["bad-catalog", "stale", "substituted"] {
        let dir = TempDir::new();
        fs::write(dir.0.join(failure), "").unwrap();
        let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), |_| yes());
        let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
        if failure == "bad-catalog" {
            let denied = call(&mut peer, request(&parent));
            assert_eq!(denied["reply"], "error", "{denied}");
            assert!(!dir.0.join("review-opened").exists());
        } else {
            given(&mut peer, &parent);
            let task = ended(&mut peer, &parent);
            assert_eq!(
                task["system_copy"]["state"],
                if failure == "stale" { "stale" } else { "failed" },
                "{task}"
            );
        }
        assert!(root.requests().is_empty());
    }
}

#[test]
fn a_success_reply_without_the_live_selection_check_is_not_an_application() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), |_| {
        Answer::Yes(json!({"record":"a-1a2b3c4d","changed":["/etc/motd"]}))
    });
    let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
    let task = given(&mut peer, &parent);
    let done = ended(&mut peer, &parent);
    assert_eq!(done["system_copy"]["state"], "failed", "{done}");
    assert!(done["system_copy"].get("applied").is_none());
    assert!(done["system_copy"].get("pending_record").is_none());
    assert_eq!(root.requests().len(), 1);
    let answer = replies(&mut peer, task["child"].as_str().unwrap());
    assert!(answer["replies"][1]["error"].is_string(), "{answer}");
}

#[test]
fn a_refusal_or_a_change_of_selection_copy_or_owner_while_the_ask_is_open_never_applies() {
    for (case, expected) in [
        ("refused", "refused"),
        ("stale", "stale"),
        ("discarded", "missing"),
        ("foreign", "missing"),
    ] {
        let dir = TempDir::new();
        let (decide, receive) = mpsc::channel();
        let mut receive = Some(receive);
        let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |_| {
            Answer::Hold(receive.take().unwrap())
        });
        let (lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
        let mut watcher = handshake(&lever.person);
        assert_eq!(call(&mut watcher, json!({"op":"list","watch":true}))["reply"], "list");
        given(&mut peer, &parent);
        root.wait_for_requests(1);
        let asking = row(&mut peer, &parent);
        watch_child(&mut watcher, &asking);
        assert_eq!(asking["system_copy"]["state"], "asking", "{asking}");
        assert_eq!(asking["system_copy"]["selected"], json!(["/etc/motd"]));
        if case == "refused" {
            decide.send(Answer::No).unwrap();
        } else {
            if case == "stale" {
                fs::write(dir.0.join("in-copy"), "different\n").unwrap();
            } else {
                fs::write(dir.0.join(case), "").unwrap();
            }
            decide.send(yes()).unwrap();
            root.wait_for_withdrawn(1);
        }
        let done = ended(&mut peer, &parent);
        watch_child(&mut watcher, &done);
        assert_eq!(done["system_copy"]["state"], expected, "{done}");
        assert!(done["system_copy"].get("pending_record").is_none(), "{done}");
        assert_eq!(done["system_copy"]["id"], COPY);
        assert!(done["system_copy"].get("applied").is_none());
    }
}

#[test]
fn the_parent_or_the_person_can_choose_a_copy_but_neither_can_exceed_policy() {
    for how in ["parent", "person", "read-only", "disabled"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = start(&dir.0, json!([]));
        let mut person = handshake(&lever.person);
        let setting = json!({"when":"ask-before-delegating"});
        let answer = call(
            &mut person,
            json!({"op":"set-delegation","expected":{},"delegation":setting}),
        );
        assert_eq!(answer["reply"], "ok", "{answer}");
        let mut task = bridge_assignment("experiment", "Private review");
        let choice = &mut task["arguments"]["assignments"][0];
        if how != "read-only" {
            choice["access"] = json!("parent");
        }
        if how == "parent" {
            choice["workspace"] = json!({"type":"system_copy"});
        }
        let n = send_calls(&dir.0, &mut peer, &parent, json!([task]));
        let event = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
        });
        assert_eq!(event["state"], "waiting", "{how} {event}");
        let detail = event["detail"].as_str().unwrap();
        assert_eq!(
            detail.contains("Outside the copy · Read-only commands"),
            how == "parent",
            "{detail}"
        );
        for text in [
            "as root offline",
            "separate protected ask",
            "disk space",
            "stays for review",
        ] {
            assert_eq!(detail.contains(text), how != "read-only", "{how} {detail}");
        }
        assert_eq!(
            event.to_string().contains("in-system-copy"),
            matches!(how, "person" | "disabled"),
            "{how} {event}"
        );
        if how == "disabled" {
            let disabled = call(
                &mut person,
                json!({"op":"set-delegation","expected":setting,"delegation":{"when":"ask-before-delegating","disabled":["fixture"]}}),
            );
            assert_eq!(disabled["reply"], "ok", "{disabled}");
        }
        let action = match how {
            "parent" => "once",
            "read-only" => "no",
            _ => "in-system-copy",
        };
        let answered = call(
            &mut person,
            json!({"op":"answer","thread":parent,"request":event["request"],"answer":action}),
        );
        assert_eq!(answered["reply"], "ok", "{how} {answered}");
        let results = tool_results(&mut peer, &parent, n);
        let receipt = &results["replies"][0];
        if matches!(how, "disabled" | "read-only") {
            assert!(receipt["error"].is_string(), "{how} {receipt}");
            assert!(!dir.0.join("copy-owner").exists());
            assert!(!dir.0.join("review-opened").exists());
        } else {
            assert_eq!(receipt["reply"], "delegated", "{how} {receipt}");
            let done = ended(&mut person, &parent);
            assert_eq!(done["system_copy"]["id"], COPY, "{how} {done}");
            assert_eq!(done["state"], "done", "{done}");
            let child = receipt["tasks"][0]["child"].as_str().unwrap();
            let record = resume(&mut person, child);
            assert_eq!(record["parent"]["system_copy"], done["system_copy"], "{record}");
            assert_eq!(record["parent"]["system_copy"]["ended"], true);
            assert_eq!(record["mode"], "read-only+never");
        }
    }
}

#[test]
fn stopping_a_run_or_withdrawing_authority_never_applies_files() {
    for how in [
        "run",
        "run-access",
        "ask",
        "checking",
        "check-access",
        "access",
        "fulcrum",
    ] {
        let dir = TempDir::new();
        let running = matches!(how, "run" | "run-access");
        let checking = matches!(how, "checking" | "check-access");
        if running {
            fs::write(dir.0.join("hold-run"), "").unwrap();
        }
        let (decide, receive) = mpsc::channel();
        let mut receive = Some(receive);
        let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |_| {
            Answer::Hold(receive.take().unwrap())
        });
        let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
        let assigned = given(&mut peer, &parent);
        let child = &assigned["child"];
        if running {
            wait_until("a command running in the copy", || dir.0.join("in-copy").exists());
        } else {
            root.wait_for_requests(1);
            if checking {
                fs::write(dir.0.join("hold-copy-check"), "").unwrap();
                decide.send(yes()).unwrap();
                wait_until("the selection being checked after the yes", || {
                    dir.0.join("checking-copy").exists()
                });
                assert_eq!(row(&mut peer, &parent)["system_copy"]["state"], "checking");
            }
        }
        match how {
            "fulcrum" => decide.send(Answer::Stopped).unwrap(),
            "access" | "run-access" | "check-access" => {
                let (_, n) = send(&mut peer, Some(&parent), "tighten");
                let events = turn_events(&mut peer, &parent, n);
                assert_eq!(text_of(&events), "after settings", "{how} {events:?}");
                assert_eq!(resume(&mut peer, &parent)["mode"], "read-only", "{how}");
            }
            _ => {
                let stopped = call(&mut peer, json!({"op":"stop","thread":child}));
                assert_eq!(stopped["reply"], "ok", "{stopped}");
            }
        }
        if checking || matches!(how, "ask" | "access") {
            root.wait_for_withdrawn(1);
        }
        let task = ended(&mut peer, &parent);
        assert_eq!(task["system_copy"]["id"], COPY);
        assert!(task["system_copy"].get("applied").is_none(), "{task}");
        assert_eq!(root.requests().len(), usize::from(!running));
        assert!(task["system_copy"].get("pending_record").is_none(), "{how} {task}");
        assert_eq!(task["system_copy"]["state"], "stopped", "{how} {task}");
        assert_eq!(task["system_copy"]["ended"], true, "{how} {task}");
        let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
        assert_eq!(
            calls.matches("\"apply\"").count(),
            usize::from(!running) + usize::from(checking),
            "{how} {calls}"
        );
    }
}

#[test]
fn a_person_can_follow_up_after_restart_without_reopening_the_experiment() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), |_| yes());
    let (mut lever, mut peer, parent) = start(&dir.0, json!([run()]));
    let given = given(&mut peer, &parent);
    let child = given["child"].as_str().unwrap();
    let done = ended(&mut peer, &parent);
    let calls = fs::read(dir.0.join("calls")).unwrap();
    lever.kill_and_wait();
    let attempts = json!([run(), {"name":"system_copy_changes","arguments":{"id":COPY}}, apply()]);
    fs::write(dir.0.join("tool-calls"), attempts.to_string()).unwrap();
    let (_lever, mut peer) = launch(&dir.0);
    let follow_up = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Use the review tools"}),
    );
    assert_eq!(follow_up["reply"], "sent", "{follow_up}");
    let events = turn_events(&mut peer, child, 2);
    let answer: Value = serde_json::from_str(&text_of(&events)).unwrap_or_else(|e| panic!("{e}: {events:?}"));
    let replies = answer["replies"].as_array().unwrap();
    assert_eq!(replies.len(), 3);
    assert!(replies.iter().all(|result| result["error"].is_string()), "{answer}");
    assert!(root.requests().is_empty());
    assert_eq!(fs::read(dir.0.join("calls")).unwrap(), calls);
    assert_eq!(row(&mut peer, &parent)["system_copy"], done["system_copy"]);
    let guides = fs::read_to_string(dir.0.join("guides")).unwrap();
    assert!(guides.contains("The system experiment ended."), "{guides}");
}

#[test]
fn deleting_the_child_keeps_the_copy_and_its_original_owner_visible_to_the_parent() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    let task = given(&mut peer, &parent);
    let child = &task["child"];
    let done = ended(&mut peer, &parent);
    assert_eq!(done["system_copy"]["id"], COPY, "{done}");
    let removed = call(&mut peer, json!({"op":"delete","thread":child}));
    assert_eq!(removed["reply"], "deleted", "{removed}");
    let after = row(&mut peer, &parent);
    assert!(after["child"].is_null(), "{after}");
    assert_eq!(after["system_copy"], done["system_copy"]);
    assert_eq!(after["system_copy"]["owner"], *child);
    assert_eq!(fs::read_to_string(dir.0.join("in-copy")).unwrap(), "hello\n");
    assert!(!fs::read_to_string(dir.0.join("calls")).unwrap().contains("discard"));
}

#[test]
fn restart_with_an_open_ask_withdraws_the_selection_instead_of_replaying_it() {
    let dir = TempDir::new();
    let (_send, receive) = mpsc::channel();
    let mut receive = Some(receive);
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |_| {
        Answer::Hold(receive.take().unwrap())
    });
    let (mut lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
    given(&mut peer, &parent);
    root.wait_for_requests(1);
    assert_eq!(row(&mut peer, &parent)["system_copy"]["state"], "asking");
    lever.kill_and_wait();
    root.wait_for_withdrawn(1);
    let (_lever, mut peer) = launch(&dir.0);
    let done = ended(&mut peer, &parent);
    assert_eq!(done["system_copy"]["state"], "stopped", "{done}");
    assert_eq!(done["system_copy"]["id"], COPY);
    assert_eq!(root.requests().len(), 1);
}

#[test]
fn after_a_yes_only_the_helpers_record_for_the_approved_files_can_explain_an_interruption() {
    for how in [
        "restart",
        "disconnect",
        "stop",
        "wrong-record",
        "wrong-files",
        "deletion",
    ] {
        let dir = TempDir::new();
        let (_send, receive) = mpsc::channel();
        let mut receive = Some(receive);
        let mut owner = Value::Null;
        let mut writing = if how == "restart" { 4 } else { 0 };
        let deleted = dir.0.join("deleted");
        let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |request| {
            if request["act"]["act"] == "applied" {
                if writing > 0 {
                    writing -= 1;
                    return Answer::Yes(json!({"records":[
                        {"record":"a-1a2b3c4d","thread":owner,"created":120,"state":"applying","files":[
                            {"path":"/etc/motd","state":"waiting"},{"path":"/etc/issue","state":"applied"}]}
                    ]}));
                }
                if how == "deletion" && !deleted.exists() {
                    return Answer::Yes(json!({"records":[]}));
                }
                return Answer::Yes(json!({"records":[
                    {"record":"a-22222222","thread":owner,"created":123,"state":"applied","files":[
                        {"path":"/etc/motd","state":"applied"},{"path":"/etc/issue","state":"applied"}]},
                    {"record":"a-1a2b3c4d","thread":owner,"created":120,"state":"partial","files":[
                        {"path":"/etc/motd","state":"not_applied"},{"path":"/etc/issue","state":"applied"}]}
                ]}));
            }
            owner = request["thread_id"].clone();
            let after = match how {
                "disconnect" | "deletion" => Answer::Fail {
                    message: "Lost after the first file".into(),
                    nothing_applied: false,
                },
                "wrong-record" => Answer::Yes(json!({"record":"a-22222222","changed":["/etc/issue","/etc/motd"]})),
                "wrong-files" => Answer::Yes(json!({"record":"a-1a2b3c4d","changed":["/etc/issue"]})),
                _ => Answer::Hold(receive.take().unwrap()),
            };
            Answer::Begin(Box::new(after))
        });
        let mut both = apply();
        both["arguments"]["paths"] = json!(["/etc/motd", "/etc/issue"]);
        let (mut lever, mut peer, parent) = start(&dir.0, json!([run(), both]));
        let task = given(&mut peer, &parent);
        if matches!(how, "restart" | "stop") {
            wait_until("the record to be saved before the files change", || {
                let status = row(&mut peer, &parent);
                status["system_copy"]["state"] == "applying" && status["system_copy"]["pending_record"] == "a-1a2b3c4d"
            });
            if how == "restart" {
                lever.kill_and_wait();
                (lever, peer) = launch(&dir.0);
            } else {
                let stopped = call(&mut peer, json!({"op":"stop","thread":task["child"]}));
                assert_eq!(stopped["reply"], "ok", "{stopped}");
            }
        }
        root.wait_for_requests(2);
        if how == "restart" {
            wait_until("an application still in progress", || root.requests().len() >= 4);
            let busy = row(&mut peer, &parent);
            assert_eq!(busy["system_copy"]["state"], "interrupted", "{busy}");
            assert!(busy["system_copy"].get("applied").is_none(), "{busy}");
            wait_until("a final check of the matching record", || root.requests().len() >= 6);
        }
        if how == "deletion" {
            let interrupted = ended(&mut peer, &parent);
            assert_eq!(interrupted["system_copy"]["state"], "interrupted", "{interrupted}");
            assert_eq!(interrupted["system_copy"]["pending_record"], "a-1a2b3c4d");
            let removed = call(&mut peer, json!({"op":"delete","thread":task["child"]}));
            assert_eq!(removed["reply"], "deleted", "{removed}");
            lever.kill_and_wait();
            fs::write(dir.0.join("deleted"), "").unwrap();
            (lever, peer) = launch(&dir.0);
        }
        wait_until("the matching journal record", || {
            row(&mut peer, &parent)["system_copy"]["state"] == "partial"
        });
        let result = ended(&mut peer, &parent);
        assert_eq!(
            result["system_copy"]["applied"],
            json!([{
                "record":"a-1a2b3c4d","changed":["/etc/issue"],"unchanged":["/etc/motd"]
            }]),
            "{how} {result}"
        );
        assert_eq!(
            root.requests()
                .iter()
                .filter(|req| req["act"]["act"] == "apply")
                .count(),
            1
        );
        if matches!(how, "wrong-record" | "wrong-files") {
            let answer = replies(&mut peer, task["child"].as_str().unwrap());
            assert!(answer["replies"][1]["error"].is_string(), "{how} {answer}");
        }
        assert_eq!(result["system_copy"]["owner"], task["child"]);
        assert_eq!(result["child"].is_null(), how == "deletion");
        assert!(result["system_copy"].get("pending_record").is_none(), "{result}");
        drop(lever);
    }
}

#[test]
fn a_full_copy_store_reports_how_to_make_room_without_sending_the_brief() {
    let dir = TempDir::new();
    fs::write(dir.0.join("copy-store-full"), "").unwrap();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    given(&mut peer, &parent);
    let task = ended(&mut peer, &parent);
    assert_eq!(task["state"], "failed", "{task}");
    let message = task["error"].as_str().unwrap();
    assert!(
        message.contains("16 system copies") && message.contains("discard"),
        "{message}"
    );
    assert!(!dir.0.join("reviews").exists());
    assert!(!dir.0.join("in-copy").exists());
}

#[test]
fn two_experiments_in_one_group_each_get_an_owned_copy_when_creation_takes_time() {
    let dir = TempDir::new();
    fs::write(dir.0.join("pair"), "").unwrap();
    fs::write(dir.0.join("hold-create"), "").unwrap();
    let (_lever, mut peer, parent) = start(&dir.0, json!([]));
    let mut group = request(&parent);
    group["report"] = json!("group");
    let mut second = group["assignments"][0].clone();
    second["purpose"] = json!("Try another setting");
    group["assignments"].as_array_mut().unwrap().push(second);
    let receipt = call(&mut peer, group);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    wait_until("both sessions to open while the first creates its copy", || {
        dir.0.join("creating-copy").exists()
            && fs::read_to_string(dir.0.join("review-sessions")).is_ok_and(|s| s.lines().count() == 2)
    });
    std::thread::sleep(Duration::from_millis(450));
    fs::remove_file(dir.0.join("hold-create")).unwrap();
    let mut tasks = Vec::new();
    wait_until("both system experiments to finish", || {
        tasks = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"]
            .as_array()
            .unwrap()
            .clone();
        tasks.len() == 2 && tasks.iter().all(|task| task["ended"].is_number())
    });
    for task in &tasks {
        assert_eq!(task["state"], "done", "{task}");
        assert_eq!(task["system_copy"]["state"], "ready", "{task}");
        assert_eq!(task["system_copy"]["owner"], task["child"]["thread"]);
        assert!(task["system_copy"]["id"].is_string());
    }
    assert_ne!(tasks[0]["system_copy"]["id"], tasks[1]["system_copy"]["id"]);
}

#[test]
fn a_copy_being_made_outside_lever_only_holds_up_the_experiment() {
    let dir = TempDir::new();
    fs::write(dir.0.join("store-busy"), "").unwrap();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    given(&mut peer, &parent);
    let event = read_until(&mut peer, |event| {
        event["event"] == "task" && event["task"]["ended"].is_number()
    });
    let done = &event["task"];
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["system_copy"]["state"], "ready", "{done}");
    let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches("\"create\"").count(), 2, "{calls}");
    assert_eq!(calls.matches("try-motd").count(), 1, "{calls}");
}

#[test]
fn stop_cancels_a_retry_waiting_for_the_copy_store() {
    let dir = TempDir::new();
    fs::write(dir.0.join("store-busy"), "").unwrap();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    let first = given(&mut peer, &parent);
    let child = first["child"].as_str().unwrap();
    let process = Path::new("/proc").join(read_pid_file(&dir.0.join("busy-pid")).to_string());
    wait_until("the busy answer to return", || !process.exists());
    assert_eq!(row(&mut peer, &parent)["system_copy"]["state"], "preparing");
    let stopped = call(&mut peer, json!({"op":"stop","thread":child}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    let task = ended(&mut peer, &parent);
    assert_eq!(task["state"], "stopped", "{task}");
    assert_eq!(task["system_copy"]["state"], "stopped", "{task}");
    assert_eq!(resume(&mut peer, child)["parent"]["system_copy"], task["system_copy"]);
    let list = call(&mut peer, json!({"op":"list"}));
    let listed = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == child)
        .unwrap();
    assert_eq!(listed["parent"]["system_copy"], task["system_copy"]);
    assert!(!dir.0.join("reviews").exists());
    let (other, turn) = send(&mut peer, None, "Another experiment");
    assert_eq!(text_of(&turn_events(&mut peer, &other, turn)), "answered");
    let second = given(&mut peer, &other);
    assert_eq!(ended(&mut peer, &other)["system_copy"]["state"], "ready");
    let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches(child).count(), 1, "{calls}");
    assert_eq!(fs::read_to_string(dir.0.join("copy-owner")).unwrap(), second["child"]);
}

fn reopen_parent(dir: &Path, peer: &mut UnixStream, parent: &str) -> u64 {
    let pids = dir.join(format!("pids-{parent}"));
    wait_until("the idle parent's session to close", || {
        fs::read_to_string(&pids)
            .unwrap()
            .lines()
            .last()
            .is_some_and(|pid| !Path::new("/proc").join(pid).join("cmdline").exists())
    });
    fs::write(dir.join("hold-check"), "").unwrap();
    let (_, turn) = send(peer, Some(parent), "Another question");
    wait_until("the parent to reopen its session", || {
        dir.join("checking-parent").exists()
    });
    turn
}

fn finish_check_during_reopen(dir: &Path, peer: &mut UnixStream, parent: &str, step: &str) -> u64 {
    let marker = if step == "probe" {
        "probing-copy"
    } else {
        "checking-copy"
    };
    let process = Path::new("/proc").join(read_pid_file(&dir.join(marker)).to_string());
    let turn = reopen_parent(dir, peer, parent);
    fs::remove_file(dir.join(format!("hold-{step}"))).unwrap();
    wait_until("the check to finish while the parent is opening", || !process.exists());
    let held = row(peer, parent);
    assert!(held["ended"].is_null(), "{held}");
    assert!(held["system_copy"].get("applied").is_none(), "{held}");
    turn
}

#[test]
fn a_selection_that_went_stale_during_parent_startup_never_reaches_the_ask() {
    let dir = TempDir::new();
    fs::write(dir.0.join("record-pids"), "").unwrap();
    fs::write(dir.0.join("hold-copy-check"), "").unwrap();
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), |_| yes());
    let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
    given(&mut peer, &parent);
    let turn = finish_check_during_reopen(&dir.0, &mut peer, &parent, "copy-check");
    fs::write(dir.0.join("stale"), "").unwrap();
    fs::remove_file(dir.0.join("hold-check")).unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "answered");
    let task = ended(&mut peer, &parent);
    assert_eq!(task["system_copy"]["state"], "stale", "{task}");
    assert!(root.requests().is_empty());
    let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches("\"apply\"").count(), 2, "{calls}");
}

#[test]
fn a_selection_checked_during_parent_startup_must_still_match_when_access_returns() {
    for expected in ["stale", "missing", "applied"] {
        let dir = TempDir::new();
        fs::write(dir.0.join("record-pids"), "").unwrap();
        let (decide, receive) = mpsc::channel();
        let mut receive = Some(receive);
        let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |_| {
            Answer::Hold(receive.take().unwrap())
        });
        let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
        given(&mut peer, &parent);
        root.wait_for_requests(1);
        fs::write(dir.0.join("hold-copy-check"), "").unwrap();
        decide.send(yes()).unwrap();
        let turn = finish_check_during_reopen(&dir.0, &mut peer, &parent, "copy-check");
        match expected {
            "stale" => fs::write(dir.0.join("in-copy"), "changed after approval\n").unwrap(),
            "missing" => fs::write(dir.0.join("discarded"), "").unwrap(),
            _ => {}
        }
        fs::remove_file(dir.0.join("hold-check")).unwrap();
        assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "answered");
        let task = ended(&mut peer, &parent);
        assert_eq!(task["system_copy"]["state"], expected, "{task}");
        assert!(task["system_copy"].get("pending_record").is_none(), "{task}");
        assert_eq!(task["system_copy"].get("applied").is_some(), expected == "applied");
        if expected != "applied" {
            root.wait_for_withdrawn(1);
        }
        assert_eq!(root.requests().len(), 1);
        let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
        assert_eq!(calls.matches("\"apply\"").count(), 3, "{calls}");
        assert_eq!(calls.matches("try-motd").count(), 1, "{calls}");
    }
}

#[test]
fn a_probe_completed_during_parent_startup_cannot_authorize_a_discarded_copy() {
    for discarded in [true, false] {
        let dir = TempDir::new();
        fs::write(dir.0.join("record-pids"), "").unwrap();
        fs::write(dir.0.join("hold-probe"), "").unwrap();
        let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
        given(&mut peer, &parent);
        let turn = finish_check_during_reopen(&dir.0, &mut peer, &parent, "probe");
        assert!(!dir.0.join("reviews").exists());
        if discarded {
            fs::write(dir.0.join("discarded"), "").unwrap();
        }
        fs::remove_file(dir.0.join("hold-check")).unwrap();
        assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "answered");
        let task = ended(&mut peer, &parent);
        assert_eq!(dir.0.join("reviews").exists(), !discarded, "{task}");
        assert_eq!(task["state"], if discarded { "failed" } else { "done" }, "{task}");
        assert_eq!(
            task["system_copy"]["state"],
            if discarded { "missing" } else { "ready" }
        );
        let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
        assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
        assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
        assert_eq!(calls.matches("/usr/bin/true").count(), if discarded { 1 } else { 2 });
        assert_eq!(calls.matches("try-motd").count(), usize::from(!discarded));
    }
}

fn changing_idle_parent(stage: &str, read_only: bool) {
    let dir = TempDir::new();
    setup(&dir.0);
    link_fixture(&dir.0, "fixture-opencode", "codex/opencode_stub.py");
    fs::write(dir.0.join("case"), "parent").unwrap();
    let file = dir.0.join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    settings["instances"]
        .as_array_mut()
        .unwrap()
        .push(opencode::instance(&dir.0));
    fs::write(file, settings.to_string()).unwrap();
    fs::write(dir.0.join("tool-calls"), json!([run(), apply()]).to_string()).unwrap();
    if stage == "run" {
        fs::write(dir.0.join("hold-run"), "").unwrap();
    }
    let (decide, receive) = mpsc::channel();
    let mut receive = Some(receive);
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |_| {
        Answer::Hold(receive.take().unwrap())
    });
    let (lever, mut peer) = launch(&dir.0);
    opencode::wait_for_version(&dir.0, &mut peer);
    call(&mut peer, json!({"op":"models","instance":"work","cwd":"/tmp"}));
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"work","cwd":"/tmp",
        "mode":"full-access","model":"opencode/example-free","effort":"high","text":"Try an experiment"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    given(&mut peer, parent);
    if stage == "run" {
        read_pid_file(&dir.0.join("running-copy"));
    } else {
        root.wait_for_requests(1);
    }
    let mut change = handshake(&lever.person);
    fs::write(dir.0.join("hold-parent-change"), "").unwrap();
    let request = if read_only {
        json!({"op":"set-mode","thread":parent,"mode":"plan"})
    } else {
        json!({"op":"set-model","thread":parent,"model":"other/example-free"})
    };
    write_frame(&mut change, &request).unwrap();
    wait_until("the parent to receive the change", || {
        dir.0.join("changing-parent").exists()
    });
    let expected = if stage == "run" {
        let process = Path::new("/proc").join(read_pid_file(&dir.0.join("running-copy")).to_string());
        fs::remove_file(dir.0.join("hold-run")).unwrap();
        wait_until("the command to finish during the model change", || !process.exists());
        "running"
    } else if read_only {
        "asking"
    } else {
        decide.send(yes()).unwrap();
        wait_until("the check after the yes to wait for the parent", || {
            let task = row(&mut peer, parent);
            task["system_copy"]["state"] == "checking" || task["ended"].is_number()
        });
        "checking"
    };
    let held = row(&mut peer, parent);
    assert!(held["ended"].is_null(), "{stage} {held}");
    assert_eq!(held["system_copy"]["state"], expected, "{held}");
    let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
    assert_eq!(
        calls.matches("\"apply\"").count(),
        usize::from(stage == "ask"),
        "{calls}"
    );
    assert_eq!(root.requests().len(), usize::from(stage == "ask"));
    assert!(root.withdrawn.lock().unwrap().is_empty());
    fs::remove_file(dir.0.join("hold-parent-change")).unwrap();
    let answer = read_until(&mut change, |event| event.get("reply").is_some());
    assert_eq!(
        answer["reply"],
        if read_only { "mode-set" } else { "model-set" },
        "{answer}"
    );
    if read_only {
        root.wait_for_withdrawn(1);
    } else if stage == "run" {
        root.wait_for_requests(1);
        decide.send(yes()).unwrap();
    }
    let done = ended(&mut peer, parent);
    assert_eq!(
        done["system_copy"]["state"],
        if read_only { "stopped" } else { "applied" },
        "{done}"
    );
    assert_eq!(root.requests().len(), 1);
}

#[test]
fn changing_an_idle_parents_model_does_not_cancel_a_command_in_the_copy() {
    changing_idle_parent("run", false);
}

#[test]
fn changing_an_idle_parents_model_holds_the_check_after_a_yes() {
    changing_idle_parent("ask", false);
}

#[test]
fn choosing_read_only_for_an_idle_parent_withdraws_the_ask_when_the_harness_confirms_it() {
    changing_idle_parent("ask", true);
}

fn wake_during(stage: &str) {
    let stage_is_ask = stage == "ask";
    let dir = TempDir::new();
    fs::write(dir.0.join("record-pids"), "").unwrap();
    if stage != "ask" {
        fs::write(dir.0.join(format!("hold-{stage}")), "").unwrap();
    }
    let (decide, receive) = mpsc::channel();
    let mut receive = Some(receive);
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |_| {
        if stage_is_ask {
            Answer::Hold(receive.take().unwrap())
        } else {
            yes()
        }
    });
    let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
    given(&mut peer, &parent);
    let marker = if stage == "create" { "creating-copy" } else { "in-copy" };
    wait_until("the child's operation", || dir.0.join(marker).exists());
    if stage == "ask" {
        root.wait_for_requests(1);
    }
    let turn = reopen_parent(&dir.0, &mut peer, &parent);
    if stage == "ask" {
        decide.send(yes()).unwrap();
    } else {
        fs::remove_file(dir.0.join(format!("hold-{stage}"))).unwrap();
    }
    std::thread::sleep(Duration::from_millis(250));
    let still = row(&mut peer, &parent);
    assert!(still["ended"].is_null(), "{stage} {still}");
    assert!(still["system_copy"].get("applied").is_none(), "{stage} {still}");
    assert!(root.withdrawn.lock().unwrap().is_empty(), "{stage}");
    assert_eq!(root.requests().len(), usize::from(stage == "ask"));
    fs::remove_file(dir.0.join("hold-check")).unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "answered");
    let done = ended(&mut peer, &parent);
    assert_eq!(done["system_copy"]["state"], "applied", "{stage} {done}");
    assert_eq!(root.requests().len(), 1);
}

#[test]
fn waking_the_parent_keeps_a_command_and_waits_to_start_the_next_step() {
    wake_during("run");
}

#[test]
fn waking_the_parent_keeps_the_protected_ask_and_waits_to_check_the_yes() {
    wake_during("ask");
}

#[test]
fn waking_the_parent_holds_the_rest_of_setup_without_losing_the_copy() {
    wake_during("create");
}

#[test]
fn an_interrupted_application_is_recovered_even_if_the_helper_starts_late() {
    let dir = TempDir::new();
    let (_release, receive) = mpsc::channel();
    let mut receive = Some(receive);
    let socket = dir.0.join("root-helper.sock");
    let root = FakeRootHelper::spawn(&socket, move |_| {
        Answer::Begin(Box::new(Answer::Hold(receive.take().unwrap())))
    });
    let (mut lever, mut peer, parent) = start(&dir.0, json!([run(), apply()]));
    let child = given(&mut peer, &parent)["child"].clone();
    wait_until("the helper to get permission", || {
        row(&mut peer, &parent)["system_copy"]["state"] == "applying"
    });
    lever.kill_and_wait();
    root.wait_for_withdrawn(1);
    fs::remove_file(&socket).unwrap();
    let (_lever, mut peer) = launch(&dir.0);
    wait_until("an interrupted application", || {
        row(&mut peer, &parent)["system_copy"]["state"] == "interrupted"
    });
    std::thread::sleep(Duration::from_secs(8));
    let late = FakeRootHelper::spawn(&socket, move |request| {
        assert_eq!(request["act"]["act"], "applied");
        Answer::Yes(json!({"records":[
            {"record":"a-1a2b3c4d","thread":child,"created":120,"state":"applied","files":[
                {"path":"/etc/motd","state":"applied"}]}
        ]}))
    });
    late.wait_for_requests(1);
    wait_until("the helper to confirm the original selection", || {
        row(&mut peer, &parent)["system_copy"]["state"] == "applied"
    });
    assert_eq!(late.requests().len(), 1);
}

#[test]
fn a_failed_first_record_write_leaves_no_pending_selection_and_the_copy_can_be_used() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), |_| {
        Answer::Begin(Box::new(Answer::Fail {
            message: "The application record could not be saved. No files changed.".into(),
            nothing_applied: true,
        }))
    });
    let (_lever, mut peer, parent) = start(&dir.0, json!([run(), apply(), run()]));
    let task = given(&mut peer, &parent);
    let done = ended(&mut peer, &parent);
    assert_eq!(done["system_copy"]["state"], "ready", "{done}");
    assert!(done["system_copy"].get("pending_record").is_none());
    assert!(done["system_copy"].get("applied").is_none());
    let answer = replies(&mut peer, task["child"].as_str().unwrap());
    assert!(
        answer["replies"][1]["error"]
            .as_str()
            .unwrap()
            .contains("No files changed")
    );
    assert_eq!(answer["replies"][2]["exit_status"], 0);
    assert_eq!(root.requests().len(), 1);
}

#[test]
fn after_manual_discard_and_restart_the_saved_placement_is_explicitly_historical() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = start(&dir.0, json!([run()]));
    given(&mut peer, &parent);
    ended(&mut peer, &parent);
    fs::write(dir.0.join("discarded"), "").unwrap();
    lever.kill_and_wait();
    let (_lever, mut peer) = launch(&dir.0);
    let task = row(&mut peer, &parent);
    let saved: crowbar_protocol::lever::TaskSystemCopy = serde_json::from_value(task["system_copy"].clone()).unwrap();
    assert!(saved.summary().contains("when the task ended"), "{}", saved.summary());
    let details = saved.details().join("\n");
    assert!(details.contains("crowbar system-copy list"), "{details}");
    assert!(details.contains("if it’s still available"), "{details}");
}

#[test]
fn a_harness_exit_during_the_probe_rechecks_the_same_copy_before_sending_the_brief_once() {
    let dir = TempDir::new();
    fs::write(dir.0.join("exit-during-probe"), "").unwrap();
    let (_lever, mut peer, parent) = start(&dir.0, json!([run()]));
    let assigned = given(&mut peer, &parent);
    let done = ended(&mut peer, &parent);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["retry"]["attempt"], 2, "{done}");
    assert_eq!(done["system_copy"]["id"], COPY);
    assert_eq!(done["system_copy"]["owner"], assigned["child"]);
    let calls = fs::read_to_string(dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
    assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
    assert_eq!(calls.matches("/usr/bin/true").count(), 2, "{calls}");
    assert_eq!(calls.matches("try-motd").count(), 1, "{calls}");
}

fn recover(parent: &str, task: &Value, kind: &str) -> Value {
    let mut request = json!({"op":"recover-tasks","thread":parent,"group":task["group"],
        "revision":task["recovery"]["revision"],"action":{"kind":kind}});
    if matches!(kind, "resume" | "send-again") {
        request["action"]["task"] = task["id"].clone();
    }
    request
}

#[test]
fn a_reconciled_system_experiment_can_return_its_results_but_cannot_be_sent_again() {
    for expected in ["applied", "partial", "changed_since", "undone", "not_applied"] {
        let dir = TempDir::new();
        let (_release, receive) = mpsc::channel();
        let mut receive = Some(receive);
        let mut owner = Value::Null;
        let root = FakeRootHelper::spawn(&dir.0.join("root-helper.sock"), move |request| {
            if request["act"]["act"] == "applied" {
                let state = if expected == "changed_since" {
                    "not_applied"
                } else {
                    expected
                };
                let (one, two) = if expected == "partial" {
                    ("applied", "not_applied")
                } else {
                    (expected, expected)
                };
                return Answer::Yes(json!({"records":[
                    {"record":"a-1a2b3c4d","thread":owner,"created":120,"state":state,"files":[
                       {"path":"/etc/motd","state":one},{"path":"/etc/issue","state":two}]}
                ]}));
            }
            owner = request["thread_id"].clone();
            Answer::Begin(Box::new(Answer::Hold(receive.take().unwrap())))
        });
        let mut both = apply();
        both["arguments"]["paths"] = json!(["/etc/motd", "/etc/issue"]);
        let (mut lever, mut peer, parent) = start(&dir.0, json!([run(), both]));
        given(&mut peer, &parent);
        wait_until("the application to start", || {
            row(&mut peer, &parent)["system_copy"]["state"] == "applying"
        });
        lever.kill_and_wait();
        root.wait_for_withdrawn(1);
        let (_lever, mut peer) = launch(&dir.0);
        wait_until("the record for the original turn", || {
            row(&mut peer, &parent)["system_copy"]["state"] == expected
        });
        let held = row(&mut peer, &parent);
        assert_eq!(held["recovery"]["state"], "uncertain", "{held}");
        let calls = fs::read(dir.0.join("calls")).unwrap();
        let response = call(&mut peer, recover(&parent, &held, "send-again"));
        assert_eq!(response["code"], "refused", "{expected} {response}");
        assert_eq!(row(&mut peer, &parent), held);
        assert_eq!(fs::read(dir.0.join("calls")).unwrap(), calls);
        assert_eq!(root.requests().len(), 2);
        let task: crowbar_protocol::lever::TaskSummary = serde_json::from_value(held.clone()).unwrap();
        assert!(crowbar_protocol::lever::RecoveryAction::for_task(&task).is_none());
        assert_eq!(
            call(&mut peer, recover(&parent, &held, "return-results"))["reply"],
            "ok"
        );
    }
}

#[test]
fn resume_checks_permission_and_isolation_before_it_consumes_an_unsent_experiment() {
    for how in ["no-tools", "read-only", "allowed"] {
        let dir = TempDir::new();
        fs::write(dir.0.join("hold-review"), "").unwrap();
        let (mut lever, mut peer, parent) = start(&dir.0, json!([run()]));
        given(&mut peer, &parent);
        wait_until("the unsent experiment", || dir.0.join("checking-review").exists());
        lever.kill_and_wait();
        fs::remove_file(dir.0.join("hold-review")).unwrap();
        if how == "no-tools" {
            fs::write(dir.0.join("bad-catalog"), "").unwrap();
        }
        let (_lever, mut peer) = launch(&dir.0);
        if how == "read-only" {
            let (_, turn) = send(&mut peer, Some(&parent), "tighten");
            assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "after settings");
            assert_eq!(resume(&mut peer, &parent)["mode"], "read-only");
        }
        let held = row(&mut peer, &parent);
        assert_eq!(held["recovery"]["state"], "unsent", "{how} {held}");
        let response = call(&mut peer, recover(&parent, &held, "resume"));
        if how == "allowed" {
            assert_eq!(response["reply"], "ok", "{response}");
            let done = ended(&mut peer, &parent);
            assert_eq!(done["state"], "done", "{done}");
            assert_eq!(done["system_copy"]["id"], COPY);
            assert_eq!(done["child"]["turn"], 2);
        } else {
            assert_eq!(response["code"], "refused", "{how} {response}");
            assert_eq!(row(&mut peer, &parent), held);
            let all = call(&mut peer, recover(&parent, &held, "resume-remaining"));
            assert_eq!(all["code"], "refused", "{how} {all}");
            assert_eq!(row(&mut peer, &parent), held);
            assert!(!dir.0.join("calls").exists());
        }
    }
}
