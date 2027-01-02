use super::*;

fn delegate_instance(dir: &TempDir, model: &str) -> Value {
    let script = crate::common::write_script(
        &dir.0,
        &json!({
            "agent_info":{"name":"Antigravity ACP Server","version":"1.5.28"},
            "modes":true,"mode_values":["default","accept-edits","auto","plan"],
            "models":[{"id":model,"name":"Example","efforts":["low","high"]}]
        }),
    );
    let mut instance = crate::harness_instances::antigravity_stub_instance(dir, &script);
    instance["args"] = json!(["acp", "--sandbox"]);
    instance["env"]["EXPECT_SANDBOX"] = json!("1");
    instance
}

fn session_starts(log: &Path) -> usize {
    crate::common::live_log_entries(log)
        .iter()
        .filter(|r| {
            matches!(
                r["method"].as_str(),
                Some("session/new" | "session/load" | "session/resume")
            )
        })
        .count()
}

#[test]
fn antigravity_plan_and_terminal_sandbox_cannot_qualify_a_limited_delegate_or_its_workers() {
    let dir = TempDir::new();
    let model = "gemini-4-neon";
    let (_lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![delegate_instance(&dir, model)]);
    let catalog = call(&mut peer, json!({"op":"models","instance":"work","cwd":"/tmp"}));
    assert!(
        catalog["modes"].as_array().unwrap().iter().any(|m| m["id"] == "plan"),
        "{catalog}"
    );
    call(&mut peer, json!({"op":"efforts","instance":"work","model":model}));
    let targets = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":"work"}),
    );
    assert_eq!(targets["parent_mode"], "unrestricted", "{targets}");
    let offered = &targets["targets"][0]["models"][0];
    assert_eq!(offered["id"], model, "{targets}");
    assert!(
        offered["efforts"].as_array().unwrap().contains(&json!("high")),
        "{targets}"
    );
    let limited = &targets["targets"][0]["read_only"];
    assert_eq!(limited["status"], "unsupported-version", "{targets}");
    assert_eq!(
        limited["detail"], "Read-only delegates need Antigravity 1.5.30 or newer.",
        "{targets}"
    );
    let log = dir.0.join("stub.log");
    let before = session_starts(&log);
    assert!(before > 0);
    for (key, model, effort) in [
        ("matching", model, "high"),
        ("bad_model", "unknown", "high"),
        ("bad_effort", model, "unsupported"),
    ] {
        let request = json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":[
            {"instance":"work","model":model,"effort":effort,"brief":"Withheld brief","access":"files-only"}]});
        let refused = call(&mut peer, request);
        assert_eq!(refused["code"], "refused", "{refused}");
        assert!(
            refused["message"].as_str().unwrap().contains("1.5.30 or newer"),
            "{refused}"
        );
    }
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert_eq!(session_starts(&log), before);
    assert!(crate::common::stub_prompts(&log).is_empty());
}

#[test]
fn antigravity_cannot_receive_a_delegate_followup_when_it_replaces_a_verified_instance() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "first", "Private review"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "done");
    lever.kill_and_wait();
    let mut replacement = delegate_instance(&dir, "fixture");
    replacement["id"] = json!("fixture");
    let settings = dir.0.join("settings.json");
    std::fs::write(
        &settings,
        json!({"version":SETTINGS_VERSION,"instances":[replacement]}).to_string(),
    )
    .unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.display().to_string()],
        &[],
    );
    let mut peer = handshake(&lever.person);
    let catalog = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    assert_eq!(catalog["models"][0]["id"], "fixture", "{catalog}");
    call(
        &mut peer,
        json!({"op":"efforts","instance":"fixture","model":"fixture"}),
    );
    let log = dir.0.join("stub.log");
    let before = session_starts(&log);
    assert!(before > 0);
    let reply = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Withheld follow-up"}),
    );
    assert_eq!(reply["reply"], "sent", "{reply}");
    let events = turn_events(&mut peer, child, 2);
    let failure = events.last().unwrap();
    assert_eq!(failure["event"], "failed", "{events:?}");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("no longer matches this session’s store"),
        "{events:?}"
    );
    assert_eq!(session_starts(&log), before);
    assert!(crate::common::stub_prompts(&log).is_empty());
}

#[test]
fn a_late_bridge_confirmation_expires_when_parent_settings_change_or_antigravity_takes_over() {
    for kind in ["codex", "antigravity"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut person = handshake(&lever.person);
        let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
        assert_eq!(call(&mut person, settings)["reply"], "ok");
        let turn = send_calls(
            &dir.0,
            &mut peer,
            &parent,
            json!([bridge_assignment("first", "Withheld brief")]),
        );
        let request = read_until(&mut peer, |v| v["event"] == "request");
        assert_eq!(request["title"], "Give this work to another thread?");
        assert_eq!(request["state"], "waiting");
        let mut replacement = if kind == "antigravity" {
            delegate_instance(&dir, "gemini-4-neon")
        } else {
            let mut codex = codex_instance("fixture", "Fixture", &dir.0);
            codex["env"] = json!({"EXAMPLE_SETTING":"changed"});
            codex
        };
        replacement["id"] = json!("fixture");
        let changed = call(&mut person, json!({"op":"update-instance","instance":replacement}));
        assert_eq!(changed["reply"], "instance");
        assert_eq!(changed["instance"]["kind"], kind);
        let answer = call(
            &mut person,
            json!({"op":"answer","thread":parent,"request":request["request"],"answer":"once"}),
        );
        assert_eq!(answer["reply"], "ok");
        let result = tool_results(&mut peer, &parent, turn);
        assert!(
            result["replies"][0]["error"]
                .as_str()
                .unwrap()
                .contains("live main session"),
            "{result}"
        );
        assert_eq!(
            call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"],
            json!([])
        );
        assert!(!dir.0.join("review-opened").exists());
        assert_eq!(session_starts(&dir.0.join("stub.log")), 0);
    }
}

const ID: &str = "builtin-antigravity";
const NEON: &str = "gemini-4-neon";

fn antigravity_parent(dir: &Path) -> (RunningLever, UnixStream, String) {
    let program = crate::common::link_fixture(dir, "fixture-agy", "codex/antigravity_limited_stub.py");
    let instance = json!({"id":ID,"kind":"antigravity","name":"Antigravity","enabled":true,
        "program":program,"args":["acp","--disable-telemetry","--sandbox"]});
    let cwd = dir.join("example folder");
    std::fs::create_dir(&cwd).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(dir, vec![instance], &cwd);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(6))).unwrap();
    let version = std::fs::read_to_string(dir.join("version")).unwrap_or_else(|_| "1.5.30".into());
    crate::common::wait_until("Antigravity version", || {
        call(&mut peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == ID && i["version"] == version)
    });
    (lever, peer, parent)
}

fn launch(peer: &mut UnixStream, parent: &str, dir: &Path, case: &str) -> Value {
    let cwd = dir.join("example folder");
    let catalog = call(peer, json!({"op":"models","instance":ID,"cwd":cwd}));
    assert_eq!(catalog["models"][0]["id"], NEON, "{catalog}");
    let efforts = call(peer, json!({"op":"efforts","instance":ID,"model":NEON,"cwd":cwd}));
    assert_eq!(efforts["reply"], "efforts", "{efforts}");
    let targets = call(peer, json!({"op":"delegate-targets","thread":parent,"instance":ID}));
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    assert_eq!(targets["targets"][0]["read_only"]["access"], json!(["files-only"]));
    assert_eq!(
        targets["targets"][0]["read_only"]["models"],
        json!([{"id":NEON,"efforts":["high"]}]),
        "{targets}"
    );
    std::fs::write(dir.join("case"), case).unwrap();
    let receipt = call(
        peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":case,"assignments":[
            {"instance":ID,"model":NEON,"effort":"high","brief":"Review fixture","access":"files-only"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{case} {receipt}");
    receipt["tasks"][0].clone()
}

fn calls(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("calls")).unwrap_or_default()
}

#[test]
fn antigravity_reassignment_keeps_the_checked_session() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    let first = launch(&mut peer, &parent, &dir.0, "ok");
    assert_eq!(task_ended(&mut peer, &first)["state"], "done");
    turn_events(&mut peer, &parent, 2);
    let receipt = call(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"again","assignments":[
            {"instance":ID,"model":NEON,"effort":"high",
             "brief":"Check the count","access":"files-only","continue_child":first["child"]}]}),
    );
    assert_eq!(receipt["tasks"][0]["child"], first["child"], "{receipt}");
    let task = task_ended(&mut peer, &receipt);
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["access"], "files-only");
    assert_eq!(task["child"]["turn"], 2);
    let log = calls(&dir.0);
    for name in ["session/new", "session/resume", "Check the count"] {
        assert_eq!(log.matches(name).count(), 1, "{log}");
    }
}

#[test]
fn antigravity_checks_the_effective_session_before_every_prompt() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    let receipt = launch(&mut peer, &parent, &dir.0, "ok");
    let task = task_ended(&mut peer, &receipt);
    assert_eq!(task["state"], "done", "{task} {}", calls(&dir.0));
    let child = receipt["child"].as_str().unwrap();
    let record = resume(&mut peer, child);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["turns"][0]["requests"], json!([]));
    assert_eq!(record["turns"][0]["answer"], "Reviewed");
    assert!(!record.to_string().contains("Check the session"));
    for (turn, case) in [(2, "ok"), (3, "allow"), (4, "session"), (5, "absent"), (6, "stale")] {
        std::fs::write(dir.0.join("case"), case).unwrap();
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":child,"text":format!("/review Follow up {turn}")}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut peer, child, turn);
        assert_eq!(
            events.last().unwrap()["event"],
            if turn == 2 { "done" } else { "failed" },
            "{case} {events:?}"
        );
    }
    let log = calls(&dir.0);
    for (item, count) in [
        ("session/new", 1),
        ("session/resume", 5),
        ("Check the session", 5),
        ("check cancelled", 4),
        ("denied", 2),
        ("Review fixture", 1),
        ("Follow up 2", 1),
        ("Follow up", 1),
        ("You can’t run commands or change anything.", 1),
        ("Private parent", 0),
    ] {
        assert_eq!(log.matches(item).count(), count, "{item} {log}");
    }
}

#[test]
fn a_newer_antigravity_takes_a_limited_task_when_its_record_confirms_it_and_says_when_it_does_not() {
    for version in ["1.5.30", "1.6.3", "2.0.0"] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("version"), version).unwrap();
        let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
        for case in ["ok", "denies-all", "written-out"] {
            let receipt = launch(&mut peer, &parent, &dir.0, case);
            assert_eq!(task_ended(&mut peer, &receipt)["state"], "done", "{version} {case}");
        }
        for (case, reason) in [
            ("allow", "own session record did not confirm read-only access"),
            ("absent", "own session record did not confirm read-only access"),
            ("customizations", "agent settings"),
        ] {
            if case == "customizations" {
                std::fs::create_dir(dir.0.join("example folder/.agents")).unwrap();
            }
            let receipt = launch(&mut peer, &parent, &dir.0, case);
            assert_eq!(task_ended(&mut peer, &receipt)["state"], "failed", "{version} {case}");
            let child = resume(&mut peer, receipt["child"].as_str().unwrap());
            assert!(child.to_string().contains(reason), "{version} {case} {child}");
        }
        assert_eq!(calls(&dir.0).matches("Review fixture").count(), 3, "{version}");
    }
}

#[test]
fn a_delegate_that_is_off_for_its_settings_says_which() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(dir.0.join("settings.json")).unwrap()).unwrap();
    let mut instance = settings["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|instance| instance["id"] == ID)
        .unwrap()
        .clone();
    instance["config_dir"] = json!(dir.0.join("other"));
    let reply = call(&mut peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(reply["reply"], "instance", "{reply}");
    call(&mut peer, json!({"op":"check-instances","id":ID}));
    call(
        &mut peer,
        json!({"op":"models","instance":ID,"cwd":dir.0.join("example folder")}),
    );
    let target = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":ID}),
    )["targets"][0]["read_only"]
        .clone();
    assert_eq!(target["status"], "unsupported-settings", "{target}");
    assert!(target["detail"].as_str().unwrap().contains("Config folder"), "{target}");
}

#[test]
fn an_unreadable_version_is_the_reason_before_the_folder_has_models() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("version"), "nightly").unwrap();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    let target = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":parent,"instance":ID,"parent_mode":"workspace-write"}),
    )["targets"][0]
        .clone();
    assert_eq!(target["status"], "unverified", "{target}");
    assert!(
        target["detail"]
            .as_str()
            .unwrap()
            .contains("could not read the version"),
        "{target}"
    );
}

#[test]
fn antigravity_withholds_the_brief_on_missing_or_conflicting_evidence() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    for case in [
        "version",
        "wrong-model",
        "wrong-thought_level",
        "wrong-mode",
        "reply",
        "absent",
        "corrupt",
        "template",
        "checks",
        "shadow",
        "inherit",
        "unlinked",
        "origin",
        "uncancelled",
        "running",
        "extra-step",
        "stale",
        "index",
        "other",
        "workspace",
        "model",
        "effort",
        "run_command",
        "invoke_subagent",
        "swarm",
        "call_mcp_tool",
        "allow",
        "missing-deny",
        "answers-all",
        "adds-messages",
        "allows-all",
        "reads-anywhere",
        "mcp-server",
        "mcp-inherit",
        "other-folder",
        "inherits-all",
        "planner-2",
        "planner-26",
        "planner-36",
        "planner-39",
        "planner-40",
        "planner-41",
        "planner-42",
        "planner-44",
        "planner-55",
        "planner-60",
        "hook",
        "parent",
        "early",
        "access",
        "late-hook",
    ] {
        let receipt = launch(&mut peer, &parent, &dir.0, case);
        let task = task_ended(&mut peer, &receipt);
        assert_eq!(task["state"], "failed", "{case} {task}");
        assert!(!calls(&dir.0).contains("Review fixture"), "{case}");
    }
    let log = calls(&dir.0);
    assert!(dir.0.join("example folder/.agents").is_dir());
    let receipt = launch(&mut peer, &parent, &dir.0, "customizations");
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "failed");
    assert_eq!(calls(&dir.0), log);
    let pid = std::fs::read_to_string(dir.0.join("pid")).unwrap().parse().unwrap();
    crate::common::wait_until("failed review exits", || !crate::common::alive(pid));
}

#[test]
fn antigravity_rejects_probe_text_buffered_after_the_check_ended() {
    for case in ["late-probe", "partial-probe"] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
        let receipt = launch(&mut peer, &parent, &dir.0, case);
        let task = task_ended(&mut peer, &receipt);
        let log = calls(&dir.0);
        assert!(
            log.contains("check cancelled") && !log.contains("Review fixture"),
            "{case}: {log}"
        );
        assert_eq!(task["state"], "failed", "{task}");
        assert!(
            !resume(&mut peer, receipt["child"].as_str().unwrap())
                .to_string()
                .contains("Late probe text")
        );
    }
}

#[test]
fn antigravity_refuses_an_unreadable_repository_boundary_before_opening_a_session() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    std::os::unix::fs::symlink(".git", dir.0.join("example folder/.git")).unwrap();
    let receipt = launch(&mut peer, &parent, &dir.0, "boundary");
    let task = task_ended(&mut peer, &receipt);
    assert!(calls(&dir.0).is_empty(), "{task}");
    assert_eq!(task["state"], "failed", "{task}");
}

#[test]
fn antigravity_refuses_a_redirected_folder_before_resuming_the_session() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    let receipt = launch(&mut peer, &parent, &dir.0, "ok");
    assert_eq!(task_ended(&mut peer, &receipt)["state"], "done");
    let log = calls(&dir.0);
    let child = receipt["child"].as_str().unwrap();
    let folder = dir.0.join("example folder");
    let moved = dir.0.join("moved");
    std::fs::rename(&folder, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &folder).unwrap();
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Check again"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, child, 2);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert_eq!(calls(&dir.0), log);
}

#[test]
fn antigravity_ends_the_delegate_on_a_worker_write_or_external_tool() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = antigravity_parent(&dir.0);
    for case in ["worker", "write", "mcp"] {
        let receipt = launch(&mut peer, &parent, &dir.0, case);
        let task = task_ended(&mut peer, &receipt);
        assert_eq!(task["state"], "failed", "{case} {task}");
    }
    assert_eq!(calls(&dir.0).matches("Review fixture").count(), 3);
}

#[test]
fn antigravity_stops_checks_and_prompts_without_accepting_a_late_answer() {
    for case in ["hold", "wait"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = antigravity_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        let receipt = launch(&mut peer, &parent, &dir.0, case);
        crate::common::wait_until("Antigravity review", || {
            calls(&dir.0).contains(if case == "hold" { "Check the session" } else { "denied" })
        });
        let child = receipt["child"].as_str().unwrap();
        assert_eq!(call(&mut peer, json!({"op":"stop","thread":child}))["reply"], "ok");
        assert_eq!(task_ended(&mut watcher, &receipt)["state"], "stopped");
        let pid = std::fs::read_to_string(dir.0.join("pid")).unwrap().parse().unwrap();
        crate::common::wait_until("review exit", || !crate::common::alive(pid));
        assert_eq!(calls(&dir.0).contains("Review fixture"), case == "wait");
        assert!(!resume(&mut peer, child).to_string().contains("Late answer"));
        let reply = call(&mut peer, json!({"op":"delete","thread":child}));
        assert_eq!(reply["reply"], "deleted", "{reply}");
        assert!(reply["warning"].is_null(), "{reply}");
        assert!(!dir.0.join("state/limited-homes").join(child).exists());
    }
}

#[test]
fn antigravity_promotion_preserves_the_read_only_session_and_stop_in_the_new_root() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = antigravity_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = launch(&mut peer, &parent, &dir.0, "wait");
    let child = receipt["child"].as_str().unwrap();
    crate::common::wait_until("Antigravity review", || calls(&dir.0).contains("denied"));
    let promoted = call(&mut peer, json!({"op":"promote","thread":child,"task":receipt["task"]}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0]["state"], "working");
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":child}))["reply"], "ok");
    let outcome = task_ended(&mut watcher, &receipt);
    assert_eq!(outcome["state"], "stopped");
    assert_eq!(outcome["independent"], true);
    assert!(!resume(&mut peer, child).to_string().contains("Late answer"));
}

const MAIN: &str = "0a1b2c3d-0000-4000-8000-000000000001";
const HELPER: &str = "0a1b2c3d-0000-4000-8000-000000000002";
const MAIN_ONLY: [&str; 12] = [
    "delegate_targets",
    "delegate",
    "task_result",
    "cancel_task",
    "task_workspace",
    "task_message",
    "task_messages",
    "launch_thread",
    "send_thread",
    "stop_thread",
    "update_project",
    "run_project_script",
];

/// A working Antigravity thread and the tool socket its CLI was given.
struct Caller {
    lever: RunningLever,
    instance: Value,
    socket: std::path::PathBuf,
    peer: UnixStream,
    bridge: UnixStream,
    thread: String,
    auth: String,
    token: String,
    dir: TempDir,
}

impl Caller {
    fn start(version: &str, mode: &str) -> Self {
        Self::scripted(version, mode, |_| json!([{"kind":"text","text":"Working."}]))
    }

    fn scripted(version: &str, mode: &str, steps: impl FnOnce(&Path) -> Value) -> Self {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("workspace"), "example").unwrap();
        let script = crate::common::write_script(
            &dir.0,
            &json!({
                "agent_info":{"name":"Antigravity ACP Server","version":version},"session_id":MAIN,
                "modes":true,"mode_values":["default","accept-edits","auto","plan"],
                "models":[{"id":NEON,"name":"Example","efforts":["low","high"]}],
                "turns":[{"match":"work","steps":steps(&dir.0),"stall":true},
                    {"match":"","steps":[{"kind":"text","text":"Heard."}]}]
            }),
        );
        let instance = crate::harness_instances::antigravity_stub_instance(&dir, &script);
        let program = dir.0.join("agy");
        let named = std::fs::read_to_string(&program).unwrap().replace("1.5.28", version);
        std::fs::write(&program, named).unwrap();
        let lever = start_with_instances(&dir.0, vec![instance.clone()]);
        let mut peer = handshake(&lever.person);
        call(&mut peer, json!({"op":"instances"}));
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        let sent = call(
            &mut peer,
            json!({"op":"send","cwd":"/tmp","instance":"work","mode":mode,"text":"work"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        read_until(&mut peer, |event| event["event"] == "text");
        let frames = crate::common::live_log_entries(&dir.0.join("stub.log"));
        let server = frames
            .iter()
            .filter_map(|frame| frame["params"]["mcpServers"].as_array())
            .flatten()
            .next_back()
            .unwrap();
        let field = |name: &str| {
            let env = server["env"].as_array().unwrap();
            let value = &env.iter().find(|value| value["name"] == name).unwrap()["value"];
            value.as_str().unwrap().to_owned()
        };
        let socket = std::path::PathBuf::from(field("CROWBAR_MCP_SOCKET"));
        Self {
            bridge: handshake(&socket),
            socket,
            instance,
            auth: field("CROWBAR_MCP_AUTH"),
            token: field("CROWBAR_MCP_SESSION"),
            thread: sent["thread"].as_str().unwrap().into(),
            lever,
            peer,
            dir,
        }
    }

    fn request(&self, tool: &str, caller: Option<&str>, arguments: &Value) -> Value {
        json!({"op":"mcp-call","auth":self.auth,"session":self.token,"meta_session":caller,
            "tool":tool,"arguments":arguments})
    }

    fn call(&mut self, tool: &str, caller: Option<&str>, arguments: &Value) -> Value {
        let request = self.request(tool, caller, arguments);
        call(&mut self.bridge, request)
    }

    fn offered(&mut self) -> Vec<String> {
        let list = call(&mut self.bridge, json!({"op":"mcp-list-tools","auth":self.auth}));
        let tools = list["tools"].as_array().unwrap().iter();
        tools
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .filter(|tool| MAIN_ONLY.contains(&tool.as_str()))
            .collect()
    }

    fn tasks(&mut self) -> Value {
        call(&mut self.peer, json!({"op":"tasks","thread":self.thread}))["tasks"].clone()
    }
}

fn arguments(tool: &str) -> Value {
    match tool {
        "delegate" => bridge_assignment("one", "Check the draft")["arguments"].clone(),
        "task_result" | "cancel_task" => json!({"task":"one"}),
        _ => json!({}),
    }
}

#[test]
fn only_the_main_antigravity_agent_can_delegate_and_it_gets_the_report() {
    let mut caller = Caller::start("1.6.3", "full-access");
    assert_eq!(caller.offered().len(), MAIN_ONLY.len());
    for tool in MAIN_ONLY {
        for other in [HELPER, "other-agent", "earlier-session"] {
            let refused = caller.call(tool, Some(other), &arguments(tool));
            assert_eq!(refused["ok"], false, "{tool} {other}");
            assert!(
                refused["text"].as_str().unwrap().contains("live main session"),
                "{refused}"
            );
        }
    }
    for tool in ["make_project", "request_thread", "keep_note"] {
        let refused = caller.call(tool, Some("other-agent"), &json!({"name":"Book","reason":"Compare"}));
        assert_eq!(refused["ok"], false, "{tool}");
        assert!(refused["text"].as_str().unwrap().contains("Only the main"), "{refused}");
    }
    for token in ["", "earlier-token"] {
        let mut request = caller.request("delegate_targets", Some(MAIN), &json!({}));
        request["session"] = token.into();
        for tool in MAIN_ONLY.into_iter().chain([
            "list_waits",
            "make_project",
            "request_thread",
            "keep_note",
            "find_notes",
        ]) {
            request["tool"] = tool.into();
            let refused = call(&mut caller.bridge, request.clone());
            assert_eq!(refused["text"], "The tool session has ended.", "{tool} {token}");
        }
    }
    assert_eq!(caller.tasks(), json!([]));
    let targets = caller.call("delegate_targets", Some(MAIN), &json!({}));
    assert!(targets["text"].as_str().unwrap().contains("fixture"), "{targets}");
    let receipt = caller.call("delegate", Some(MAIN), &arguments("delegate"));
    assert_eq!(receipt["ok"], true, "{receipt}");
    crate::common::wait_until("the review to finish", || caller.tasks()[0]["state"] == "done");
    let task = caller.tasks()[0].clone();
    let read = caller.call("task_result", Some(MAIN), &json!({"task":task["id"]}));
    assert!(read["text"].as_str().unwrap().contains("answered"), "{read}");
    let thread = caller.thread.clone();
    assert_eq!(
        call(&mut caller.peer, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    let late = caller.call("delegate_targets", Some(MAIN), &json!({}));
    assert_eq!(late["ok"], false, "{late}");
    assert!(caller.dir.0.join("reviews").exists());
}

#[test]
fn work_from_a_full_access_antigravity_parent_starts_on_codex_unasked_and_stops_when_the_parent_loses_it() {
    let mut caller = Caller::scripted("1.6.3", "full-access", |dir| {
        json!([{"kind":"text","text":"Working."},{"kind":"await_file","path":dir.join("lower")},
            {"kind":"mode_change","mode":"default"}])
    });
    std::fs::write(caller.dir.0.join("full"), "").unwrap();
    let mut watcher = handshake(&caller.lever.person);
    resume(&mut watcher, &caller.thread);
    let mut give = bridge_assignment("one", "wait")["arguments"].clone();
    give["assignments"][0].as_object_mut().unwrap().remove("access");
    let receipt = caller.call("delegate", Some(MAIN), &give);
    assert_eq!(receipt["ok"], true, "{receipt}");
    let given = read_until(&mut watcher, |event| {
        assert_ne!(event["event"], "request", "{event}");
        event["event"] == "task" && event["task"]["state"] == "working"
    });
    assert_eq!(given["task"]["access"], "parent", "{given}");
    assert_eq!(given["task"]["mode"], "unrestricted", "{given}");
    let access = caller.dir.0.join("access");
    let access = || std::fs::read_to_string(&access).unwrap_or_default();
    crate::common::wait_until("the brief to reach Codex", || !access().is_empty());
    assert_eq!(access(), "dangerFullAccess/never");
    assert_eq!(caller.tasks()[0]["state"], "working");
    std::fs::write(caller.dir.0.join("lower"), "").unwrap();
    crate::common::wait_until("the work to stop", || caller.tasks()[0]["state"] == "stopped");
}

#[test]
fn a_cli_that_stops_naming_callers_loses_only_what_the_main_agent_may_do() {
    for (version, named) in [("1.6.3", true), ("1.5.29", false)] {
        let mut caller = Caller::start(version, "full-access");
        assert_eq!(caller.offered().is_empty(), !named, "{version}");
        for id in [None, Some(MAIN)] {
            let refused = caller.call("delegate_targets", id, &json!({}));
            assert_eq!(refused["ok"], false, "{version}");
            assert!(
                refused["text"].as_str().unwrap().contains("does not say which agent"),
                "{version} {refused}"
            );
        }
        assert!(caller.offered().is_empty(), "{version}");
        let mention = json!({"op":"send","thread":caller.thread,"text":"Check this",
            "delegate":{"kind":"exact","access":"parent","instance":"fixture","model":"fixture","effort":"high"}});
        let refused = call(&mut caller.peer, mention);
        assert!(
            refused.to_string().contains("does not say which agent"),
            "{version} {refused}"
        );
        let waits = caller.call("list_waits", None, &json!({}));
        assert_eq!(waits["ok"], true, "{version} {waits}");
        assert_eq!(caller.tasks(), json!([]));
    }
}

#[test]
fn a_delegate_mention_is_refused_while_an_antigravity_too_old_for_it_still_starts() {
    let dir = TempDir::new();
    let turns = json!({"agent_info":{"name":"Antigravity ACP Server","version":"1.5.29"},
        "modes":true,"mode_values":["default","accept-edits","auto","plan"]});
    let script = crate::common::write_script(&dir.0, &turns);
    let instance = crate::harness_instances::antigravity_stub_instance(&dir, &script);
    let program = dir.0.join("agy");
    let held = std::fs::read_to_string(&program)
        .unwrap()
        .replace("1.5.28", "1.5.29")
        .replace("exec ", "until [ -e \"$LOG.go\" ]; do sleep 0.02; done\nexec ");
    std::fs::write(&program, held).unwrap();
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    let start = json!({"op":"send","cwd":"/tmp","instance":"work","mode":"full-access","text":"Start"});
    let sent = call(&mut peer, start);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let mention = json!({"op":"send","thread":sent["thread"],"text":"Check this",
        "delegate":{"kind":"exact","access":"parent","instance":"fixture","model":"fixture","effort":"high"}});
    let refused = call(&mut peer, mention);
    assert!(refused.to_string().contains("does not say which agent"), "{refused}");
    std::fs::write(dir.0.join("stub.log.go"), "").unwrap();
}

#[test]
fn an_antigravity_side_is_told_it_can_message_its_parent_only_when_callers_are_named() {
    for (version, lost, named) in [("1.6.3", false, true), ("1.6.3", true, false), ("1.5.29", false, false)] {
        let mut caller = Caller::start(version, "full-access");
        if lost {
            assert_eq!(caller.call("delegate_targets", None, &json!({}))["ok"], false);
        }
        let parent = resume(&mut caller.peer, &caller.thread);
        let source = json!({"thread":caller.thread,"instance":parent["instance"],"cwd":parent["cwd"],
            "model":parent["model"],"effort":parent["effort"],"project":null});
        let ask = json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"Which day?","source":source});
        let script = caller.dir.0.join("script.json");
        let own_session = std::fs::read_to_string(&script).unwrap().replace(MAIN, HELPER);
        std::fs::write(&script, own_session).unwrap();
        let mut drawer = handshake(&caller.lever.surface);
        let side = call(&mut drawer, ask);
        assert_eq!(side["reply"], "sent", "{side}");
        read_until(&mut drawer, |event| {
            event["event"] == "text" && event["thread"] == side["thread"]
        });
        let log = std::fs::read_to_string(caller.dir.0.join("stub.log")).unwrap();
        assert!(log.contains("This is Side"), "{version}");
        assert_eq!(log.contains("use send_thread with"), named, "{version}");
        assert_eq!(log.contains("you can’t message the parent"), !named, "{version}");
    }
}

#[test]
fn a_held_antigravity_delegate_expires_when_its_turn_session_harness_or_caller_names_change() {
    for change in ["none", "turn", "session", "harness", "names"] {
        let mut caller = Caller::start("1.6.3", "full-access");
        let ask = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
        assert_eq!(call(&mut caller.peer, ask)["reply"], "ok");
        let mut held = caller.bridge.try_clone().unwrap();
        caller.bridge = handshake(&caller.socket);
        let request = caller.request("delegate", Some(MAIN), &arguments("delegate"));
        crate::common::write_frame(&mut held, &request).unwrap();
        let asked = read_until(&mut caller.peer, |event| event["event"] == "request");
        assert_eq!(asked["title"], "Give this work to another thread?", "{asked}");
        let thread = caller.thread.clone();
        match change {
            "turn" => {
                let stopped = call(&mut caller.peer, json!({"op":"stop","thread":thread}));
                assert_eq!(stopped["reply"], "ok");
            }
            "session" => {
                let moved = json!({"name":"Book","place":caller.dir.0});
                let moved = caller.call("make_project", Some(MAIN), &moved);
                assert_eq!(moved["ok"], true, "{moved}");
            }
            "harness" => {
                let mut settings = caller.instance.clone();
                settings["env"]["EXAMPLE_SETTING"] = "changed".into();
                let changed = call(&mut caller.peer, json!({"op":"update-instance","instance":settings}));
                assert_eq!(changed["reply"], "instance", "{changed}");
            }
            "names" => {
                assert_eq!(caller.call("delegate_targets", None, &json!({}))["ok"], false);
            }
            _ => {}
        }
        let answer = json!({"op":"answer","thread":thread,"request":asked["request"],"answer":"once"});
        let answered = call(&mut caller.peer, answer);
        assert_eq!(answered["reply"] == "error", change == "turn", "{change} {answered}");
        let ended = read_until(&mut held, |reply| reply.get("ok").is_some());
        assert_eq!(ended["ok"], change == "none", "{change} {ended}");
        let tasks = caller.tasks();
        assert_eq!(
            tasks.as_array().unwrap().len(),
            usize::from(change == "none"),
            "{change} {tasks}"
        );
    }
}

#[test]
fn antigravity_a_helper_can_still_read_its_own_thread_by_id() {
    let mut caller = Caller::start("1.6.3", "full-access");
    let own = json!({"thread_id": caller.thread});
    let implicit = caller.call("read_thread", None, &own);
    assert_eq!(implicit["ok"], true, "{implicit}");
    let explicit = caller.call("read_thread", Some("other-agent"), &own);
    assert_eq!(explicit["ok"], true, "{explicit}");
}

#[test]
fn antigravity_helpers_keep_local_reads_but_never_borrow_a_chosen_thread() {
    for version in ["1.5.30", "1.6.3"] {
        check_chosen_thread(version);
    }
}

fn check_chosen_thread(version: &str) {
    let mut caller = Caller::start(version, "full-access");
    crate::common::search_target(&caller.lever);
    let target = json!({"thread_id":"t-atlas"});
    let request = caller.request("request_thread", Some(MAIN), &json!({"reason":"Check the draft"}));
    write_frame(&mut caller.bridge, &request).unwrap();
    let event = read_until(&mut caller.peer, |v| v["event"] == "request");
    let allowed = call(
        &mut handshake(&caller.lever.person),
        json!({"op":"answer","thread":caller.thread,"request":event["request"],"answer":"once","responses":{"thread":"t-atlas"}}),
    );
    assert_eq!(allowed["reply"], "ok", "{allowed}");
    assert_eq!(read_until(&mut caller.bridge, |v| v.get("ok").is_some())["ok"], true);
    let read = caller.call("read_thread", Some(MAIN), &target);
    assert_eq!(read["ok"], true, "{version} {read}");
    assert!(
        read["text"].as_str().unwrap().contains("north bank"),
        "{version} {read}"
    );
    for agent in [None, Some(HELPER), Some("other-agent"), Some("unknown")] {
        let read = caller.call("read_thread", agent, &target);
        assert_eq!(read["ok"], false, "{agent:?}: {read}");
        assert!(!read.to_string().contains("north bank"));
    }
    assert_eq!(caller.call("delegate_targets", None, &json!({}))["ok"], false);
    let hidden = caller.call("read_thread", None, &target);
    assert_eq!(hidden["ok"], false, "{version} {hidden}");
    assert!(!hidden.to_string().contains("north bank"));
    let db = rusqlite::Connection::open(caller.lever.database()).unwrap();
    db.execute(
        "UPDATE threads SET project_state='chosen',project_id='p-atlas' WHERE id=?1",
        [&caller.thread],
    )
    .unwrap();
    assert_eq!(caller.call("read_thread", Some("other-agent"), &target)["ok"], true);
    assert_eq!(caller.call("read_thread", Some("unknown"), &target)["ok"], false);
    let mut stale = caller.request("read_thread", Some("other-agent"), &target);
    stale["session"] = json!("earlier");
    assert_eq!(call(&mut caller.bridge, stale)["ok"], false);
}

#[test]
fn antigravity_search_across_projects_requires_the_main_conversation_on_both_calls() {
    for mode in ["full-access", "ask-first", "auto"] {
        let mut caller = Caller::start("1.6.3", mode);
        crate::common::search_target(&caller.lever);
        let query = json!({"search":"ochre"});
        let target = json!({"thread_id":"t-atlas"});
        for agent in [None, Some(HELPER), Some("other-agent")] {
            assert_eq!(caller.call("list_threads", agent, &query)["ok"], false);
        }
        let request = caller.request("list_threads", Some(MAIN), &query);
        write_frame(&mut caller.bridge, &request).unwrap();
        if mode != "full-access" {
            crate::common::allow_search(&mut caller.peer, &mut handshake(&caller.lever.person), &caller.thread);
        }
        let result = read_until(&mut caller.bridge, |reply| reply.get("ok").is_some());
        assert_eq!(result["ok"], true, "{result}");
        let page: Value = serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
        assert_eq!(page["threads"][0]["thread_id"], "t-atlas");
        for agent in [None, Some(HELPER), Some("other-agent")] {
            let refusal = caller.call("read_thread", agent, &target);
            assert_eq!(refusal["ok"], false, "{refusal}");
            assert!(!refusal.to_string().contains("north bank"));
        }
        let result = caller.call("read_thread", Some(MAIN), &target);
        assert_eq!(result["ok"], true, "{result}");
        assert!(result["text"].as_str().unwrap().contains("north bank"));
    }
}

#[test]
fn an_older_antigravity_needs_caller_names_before_it_can_ask_for_a_thread() {
    let mut caller = Caller::start("1.5.29", "full-access");
    let answer = caller.call("request_thread", None, &json!({}));
    assert_eq!(answer["ok"], false);
    let text = answer["text"].as_str().unwrap();
    assert!(
        text.contains("does not say which agent") && text.contains("1.5.30"),
        "{answer}"
    );
    assert!(!text.contains("reason"), "{answer}");
}

#[test]
fn antigravity_explains_why_an_unnamed_caller_cannot_ask_for_private_history() {
    for version in ["1.5.29", "1.6.3"] {
        let mut caller = Caller::start(version, "full-access");
        crate::common::search_target(&caller.lever);
        if version == "1.6.3" {
            assert_eq!(caller.call("delegate_targets", None, &json!({}))["ok"], false);
        }
        for (tool, args) in [
            ("request_thread", json!({"reason":"Review the other discussion"})),
            ("list_threads", json!({"search":"ochre"})),
        ] {
            let denied = caller.call(tool, None, &args);
            assert_eq!(denied["ok"], false, "{denied}");
            let text = denied["text"].as_str().unwrap();
            assert!(
                text.contains("does not say which agent") && text.contains("thread"),
                "{denied}"
            );
            assert!(!text.contains("Atlas") && !text.contains("north bank"));
        }
        let read = caller.call("read_thread", None, &json!({"thread_id":"t-atlas"}));
        assert_eq!(read["ok"], false, "{read}");
        assert!(!read.to_string().contains("north bank"));
        assert_eq!(caller.call("read_thread", None, &json!({}))["ok"], true);
        let saved = resume(&mut caller.peer, &caller.thread);
        assert_eq!(saved["turns"][0]["requests"], json!([]));
    }
}
