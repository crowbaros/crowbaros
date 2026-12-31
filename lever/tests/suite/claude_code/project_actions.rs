use super::*;
use std::fs;

mod setup;

fn action(id: &str, tool: &str, arguments: Value) -> Value {
    json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments})
}

fn update(id: &str) -> Value {
    action(
        id,
        "update_project",
        json!({"project":"work","scripts":[{"id":"pdf","name":"Build PDF","command":"printf draft > book","run_on_copy_create":true}]}),
    )
}

fn start(dir: &Path, steps: Value, mode: &str) -> (RunningLever, UnixStream, String, Value) {
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    let (lever, mut peer) = configured_parent(
        dir,
        json!({"version":"2.1.345","rules":[{"contains":"Project work","steps":steps}]}),
    );
    let project = call(&mut peer, json!({"op":"open-project","path":work}))["project"].clone();
    assert!(project.is_string());
    let other = dir.join("Private");
    fs::create_dir(&other).unwrap();
    assert_eq!(
        call(&mut peer, json!({"op":"open-project","path":other}))["reply"],
        "project-saved"
    );
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","mode":mode,"project":project,"cwd":work,"text":"Project work"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    (lever, peer, sent["thread"].as_str().unwrap().into(), project)
}

fn calls(dir: &Path) -> Value {
    Value::Array(
        live_log_entries(&dir.join("log"))
            .into_iter()
            .filter(|v| v["event"] == "mcp")
            .map(|v| json!([v["id"], v["ok"]]))
            .collect(),
    )
}

fn project(peer: &mut UnixStream) -> Value {
    call(peer, json!({"op":"list-projects","search":"work"}))["projects"][0].clone()
}

#[test]
fn only_the_verified_main_call_can_prepare_actions_and_it_cannot_grant_trust_or_edit_another_project() {
    let dir = TempDir::new();
    let steps = json!([
        {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
            action("helper-list","list_projects",json!({})),update("helper"),{"step":"text","text":"Checked"}
        ]},
        action("other","update_project",json!({"project":"Private","pinned":true})),
        action("trust","update_project",json!({"project":"work","trusted_setup":[]})),
        action("preferences","update_project",json!({"project":"work","defaults":{}})),
        action("icon","update_project",json!({"project":"work","icon":"pencil"})),
        update("main"), {"step":"text","text":"Prepared"}
    ]);
    let (_lever, mut peer, thread, id) = start(&dir.0, steps, "full-access");
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        calls(&dir.0),
        json!([
            ["helper-list", true],
            ["helper", false],
            ["other", false],
            ["trust", false],
            ["preferences", false],
            ["icon", false],
            ["main", true]
        ]),
        "{events:?}"
    );
    let saved = project(&mut peer);
    assert_eq!(saved["id"], id);
    assert_eq!(saved["scripts"][0]["name"], "Build PDF");
    assert_eq!(saved["trusted_setup"], json!([]));
    assert!(!dir.0.join("work/book").exists());
    assert_eq!(
        call(&mut peer, json!({"op":"list-projects","pinned_only":true}))["projects"],
        json!([])
    );
}

#[test]
fn limited_modes_ask_for_the_whole_change_once_and_recheck_the_project_after_approval() {
    for (mode, answer, stale) in [
        ("plan", "no", false),
        ("auto", "no", false),
        ("accept-edits", "once", true),
        ("ask-first", "once", false),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer, thread, id) =
            start(&dir.0, json!([update("save"),{"step":"text","text":"Finished"}]), mode);
        let mut person = handshake(&lever.person);
        let event = read_until(&mut peer, |e| {
            matches!(e["event"].as_str(), Some("request" | "done" | "failed"))
        });
        if mode == "plan" {
            assert_eq!(event["event"], "done", "{event}");
        } else {
            assert_eq!(event["title"], "Update this project?", "{mode}: {event}");
            let detail = event["detail"].as_str().unwrap();
            for want in [
                id.as_str().unwrap(),
                dir.0.join("work").to_str().unwrap(),
                "Build PDF",
                "printf draft > book",
                "Proposed for copy setup",
            ] {
                assert!(detail.contains(want), "{mode}: {detail}");
            }
            assert_eq!(project(&mut person)["scripts"], json!([]));
            if stale {
                assert_eq!(
                    call(&mut person, json!({"op":"update-project","project":id,"pinned":true}))["reply"],
                    "project-updated"
                );
            }
            let answered = call(
                &mut person,
                json!({"op":"answer","thread":thread,"request":event["request"],"answer":answer}),
            );
            assert_eq!(answered["reply"], "ok", "{answered}");
            let events = turn_events(&mut peer, &thread, 1);
            assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        }
        let saved = project(&mut person);
        let allowed = answer == "once" && !stale;
        assert_eq!(calls(&dir.0), json!([["save", allowed]]), "{mode}");
        assert_eq!(saved["scripts"].as_array().unwrap().len(), usize::from(allowed));
        assert_eq!(saved["pinned"], stale);
        assert!(!dir.0.join("work/book").exists());
    }
}

fn launch_with_actions(
    dir: &Path,
    mode: &str,
    steps: Value,
    command: &str,
) -> (RunningLever, UnixStream, String, Value) {
    let groups = dir.join("groups");
    fs::create_dir(&groups).unwrap();
    fs::write(groups.join("cgroup.procs"), "").unwrap();
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    let (lever, mut peer) = configured_parent_with_args(
        dir,
        json!({"version":"2.1.345","rules":[{"contains":"Run the action","steps":steps}]}),
        &["--cgroup-dir".into(), groups.to_str().unwrap().into()],
    );
    let id = call(&mut peer, json!({"op":"open-project","path":work}))["project"].clone();
    let saved = call(
        &mut peer,
        json!({"op":"update-project","project":id,"scripts":[{"id":"tests","name":"Run tests","command":command,"run_on_copy_create":true}]}),
    );
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    let receipt = call(
        &mut peer,
        json!({"op":"launch-thread","project":id,"instance":"claude-code","model":"sonnet","mode":mode}),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let thread = receipt["thread_id"].as_str().unwrap();
    simulated_action_group(&groups, id.as_str().unwrap(), thread);
    let request = json!({"op":"run-project-script","project":id,"script_id":"tests","thread_id":thread,"expected_revision":saved["revision"]});
    (lever, peer, thread.to_owned(), request)
}

pub(crate) fn simulated_action_group(groups: &Path, project: &str, thread: &str) {
    let parent = groups.join("threads/.projects").join(project);
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("cgroup.procs"), "").unwrap();
    fs::write(parent.join("cgroup.events"), "populated 0\n").unwrap();
    let owner = parent.join(thread);
    let action = owner.join("project-action");
    fs::create_dir_all(&action).unwrap();
    for group in [&owner, &action] {
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
    }
}

pub(crate) fn exercise_script_examples(mut run: Value, mut cancel: Value) -> (Value, Value) {
    let dir = TempDir::new();
    let (lever, mut person, _, prepared) = launch_with_actions(&dir.0, "ask-first", json!([]), "pwd");
    let mut drawer = watch(&lever);
    for field in ["project", "script_id", "expected_revision", "thread_id"] {
        run[field] = prepared[field].clone();
    }
    let result = call(&mut person, run);
    assert_eq!(result["status"], "succeeded", "{result}");
    let starting = script_event(&mut drawer, "starting");
    assert_eq!(starting["run_id"], result["run_id"]);
    cancel["run_id"] = result["run_id"].clone();
    assert_eq!(call(&mut person, cancel)["code"], "refused");
    (starting, result)
}

fn watch(lever: &RunningLever) -> UnixStream {
    let mut drawer = handshake(&lever.surface);
    assert_eq!(
        call(&mut drawer, json!({"op":"projects","watch":true}))["reply"],
        "projects"
    );
    drawer
}

fn script_event(peer: &mut UnixStream, status: &str) -> Value {
    read_until(peer, |v| v["event"] == "project-script" && v["status"] == status)
}

#[test]
fn the_person_and_authorized_agent_run_the_same_saved_command_in_its_folder() {
    let dir = TempDir::new();
    let command = r#"pwd; printf '%s' "$CROWBAR_THREAD_ID"; printf warning >&2; printf x >> runs"#;
    let run = |id| action(id, "run_project_script", json!({"project":"work","script_id":"tests"}));
    let steps = json!([
        {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
            run("helper"),{"step":"text","text":"Checked"}
        ]},
        action("another","run_project_script",json!({"project":"work","script_id":"tests","thread_id":"t-other"})),
        action("setup","run_project_script",json!({"project":"work","script_id":"tests","setup":true})),
        action("request","run_project_script",json!({"project":"work","script_id":"tests","request_id":"mine"})),
        run("main"),{"step":"text","text":"Finished"}
    ]);
    let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, "full-access", steps, command);
    let mut drawer = watch(&lever);
    let work = dir.0.join("work");
    let first = call(&mut peer, request.clone());
    assert_eq!(first["reply"], "project-script", "{first}");
    assert_eq!(first["status"], "succeeded", "{first}");
    assert_eq!(first["exit_code"], 0);
    assert_eq!(first["command"], command);
    assert_eq!(first["cwd"], json!(work));
    assert_eq!(first["stdout"], format!("{}\n{thread}", work.display()));
    assert_eq!(first["stderr"], "warning");
    assert_eq!(script_event(&mut drawer, "starting")["run_id"], first["run_id"]);
    assert_eq!(script_event(&mut drawer, "succeeded")["stdout"], first["stdout"]);
    let (_, turn) = send_to(&mut peer, Some(&thread), None, "Run the action", &work);
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        calls(&dir.0),
        json!([
            ["helper", false],
            ["another", false],
            ["setup", false],
            ["request", false],
            ["main", true]
        ]),
        "{events:?}"
    );
    let second = script_event(&mut drawer, "succeeded");
    for field in [
        "project",
        "thread_id",
        "script_id",
        "command",
        "cwd",
        "name",
        "stdout",
        "stderr",
        "exit_code",
    ] {
        assert_eq!(first[field], second[field], "{field}");
    }
    assert_ne!(first["run_id"], second["run_id"]);
    for run in [&first, &second] {
        assert_eq!(run.get("request_id"), None, "{run}");
    }
    assert_eq!(fs::read(work.join("runs")).unwrap(), b"xx");
    assert_eq!(call(&mut peer, request)["reply"], "error");
    assert_eq!(fs::read(work.join("runs")).unwrap(), b"xx");
}

#[test]
fn two_clients_that_start_the_same_action_at_once_each_follow_their_own_run() {
    let dir = TempDir::new();
    let (lever, mut person, thread, request) =
        launch_with_actions(&dir.0, "ask-first", json!([]), "printf ready; sleep 30");
    let launch = json!({"op":"launch-thread","project":request["project"],"instance":"claude-code",
        "model":"sonnet","mode":"ask-first"});
    let launched = call(&mut person, launch);
    let beside = launched["thread_id"].as_str().unwrap();
    simulated_action_group(&dir.0.join("groups"), request["project"].as_str().unwrap(), beside);
    let mut watcher = watch(&lever);
    let longest = "x".repeat(128);
    for (threads, end) in [
        ([json!(thread), json!(beside)], "stopped"),
        ([Value::Null, Value::Null], "failed"),
    ] {
        let mut clients = Vec::new();
        for (name, thread) in ["phone", &longest].into_iter().zip(threads) {
            let mut run = request.clone();
            run["request_id"] = name.into();
            run["thread_id"] = thread;
            run.as_object_mut().unwrap().retain(|_, value| !value.is_null());
            let mut client = handshake(&lever.person);
            write_frame(&mut client, &run).unwrap();
            clients.push((name, client));
        }
        let mut seen: Vec<Value> = Vec::new();
        let mut follow = |field: &str, value: &str| {
            let reached = |seen: &[Value], name: &str| {
                seen.iter()
                    .find(|event| event["request_id"] == name && event[field] == value)
                    .map(|event| event["run_id"].clone())
            };
            loop {
                if let (Some(first), Some(second)) = (reached(&seen, "phone"), reached(&seen, &longest)) {
                    for event in &seen {
                        let own = if event["request_id"] == "phone" {
                            &first
                        } else {
                            &second
                        };
                        assert_eq!(event["run_id"], *own, "{event}");
                    }
                    assert_ne!(first, second);
                    return [first, second];
                }
                seen.push(read_until(&mut watcher, |v| v["event"] == "project-script"));
            }
        };
        let runs = if end == "stopped" {
            follow("stdout", "ready")
        } else {
            follow("status", "starting")
        };
        for ((name, client), run) in clients.iter_mut().zip(&runs) {
            if end == "stopped" {
                let cancel = json!({"op":"cancel-project-script","run_id":run});
                assert_eq!(call(&mut person, cancel)["reply"], "ok");
            }
            let result = read_until(client, |v| v.get("reply").is_some());
            assert_eq!(result["status"], end, "{result}");
            assert_eq!(result["run_id"], *run, "{result}");
            assert_eq!(result["request_id"], *name, "{result}");
        }
        assert_eq!(follow("status", end), runs);
    }
}

const LONG_FAILURE: &str = "seq 1 20000; echo 'Chapter nine stopped'; \
     seq 1 30000 >&2; echo 'Missing map.png' >&2; exit 2";

fn shows_the_end_of_both_streams(run: &Value, limit: usize) {
    for (stream, lines, last) in [
        ("stdout", 20_000, "Chapter nine stopped\n"),
        ("stderr", 30_000, "Missing map.png\n"),
    ] {
        let text = run[stream].as_str().unwrap();
        assert!(text.len() <= limit, "{stream}: {}", text.len());
        assert!(text.starts_with("1\n2\n3\n"), "{stream}: {text}");
        assert!(text.ends_with(&format!("\n{lines}\n{last}")), "{stream}: {text}");
        let left_out = run[format!("{stream}_omitted_bytes")].as_u64().unwrap() as usize;
        let marker = text.lines().find(|line| line.starts_with('[')).unwrap();
        assert_eq!(marker.replace(',', ""), format!("[{left_out} bytes left out here]"));
        let printed = (1..=lines).map(|n| n.to_string().len() + 1).sum::<usize>() + last.len();
        let added = text.len() + left_out - printed;
        assert!(
            (marker.len() + 1..=marker.len() + 2).contains(&added),
            "{stream}: {added}"
        );
        assert_eq!(run[format!("{stream}_truncated")], true);
    }
}

fn agent_sees_the_end_of_both_streams(result: &str) {
    assert!(result.len() < 10_000, "{}", result.len());
    let run = serde_json::from_str(result).unwrap_or_else(|err| panic!("{err}: {result}"));
    shows_the_end_of_both_streams(&run, 5_000);
}

fn terminal(dir: &Path, lever: &RunningLever, args: &[&str]) -> std::process::Output {
    let runtime = dir.join("terminal");
    fs::create_dir_all(runtime.join("crowbar-lever")).unwrap();
    std::os::unix::fs::symlink(&lever.person, runtime.join("crowbar-lever/person")).unwrap();
    std::process::Command::new(common::built_example("terminal-client"))
        .args(args)
        .env("XDG_RUNTIME_DIR", runtime)
        .current_dir(dir.join("work"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn the_end_of_a_long_failed_action_reaches_the_person_the_drawer_the_agent_and_the_terminal() {
    let dir = TempDir::new();
    let run = |id| action(id, "run_project_script", json!({"project":"work","script_id":"tests"}));
    let steps = json!([run("main"), {"step":"text","text":"Finished"}]);
    let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, "full-access", steps, LONG_FAILURE);
    let mut drawer = watch(&lever);
    let reply = call(&mut peer, request);
    assert_eq!(reply["status"], "failed", "{reply}");
    shows_the_end_of_both_streams(&reply, 32 * 1024);
    let event = script_event(&mut drawer, "failed");
    shows_the_end_of_both_streams(&event, 32 * 1024);

    resume(&mut peer, &thread);
    let ran = terminal(&dir.0, &lever, &["--resume", &thread, "Run the action"]);
    let said = String::from_utf8(ran.stderr).unwrap();
    let (act, shown) = said
        .lines()
        .find_map(|line| line.split_once(" (failed): "))
        .unwrap_or_else(|| panic!("{said}"));
    assert_eq!(act, "[act] crowbar_run_project_script");
    agent_sees_the_end_of_both_streams(shown);
    assert_eq!(calls(&dir.0), json!([["main", false]]));
    let events = turn_events(&mut peer, &thread, 1);
    let act = events
        .iter()
        .find(|event| event["event"] == "act" && event["state"] == "failed")
        .unwrap();
    agent_sees_the_end_of_both_streams(act["detail"].as_str().unwrap());
}

#[test]
fn a_long_action_reports_output_keeps_stop_responsive_and_dies_when_the_caller_goes_away() {
    for cancellation in ["cancel", "all", "thread", "disconnect"] {
        let dir = TempDir::new();
        let command = "printf ready; sleep 30 & echo $! > child; wait; printf late > wrong";
        let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
        let mut drawer = watch(&lever);
        let mut person = handshake(&lever.person);
        write_frame(&mut peer, &request).unwrap();
        let starting = script_event(&mut drawer, "starting");
        let progress = read_until(&mut drawer, |v| {
            v["event"] == "project-script" && v["stdout"] == "ready"
        });
        assert_eq!(progress["status"], "running", "{progress}");
        assert_eq!(progress["run_id"], starting["run_id"]);
        let id = &progress["run_id"];
        let work = dir.0.join("work");
        common::wait_until("the shell’s child process", || {
            work.join("child").metadata().is_ok_and(|m| m.len() > 0)
        });
        let child = fs::read_to_string(work.join("child"))
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert!(common::alive(child));
        assert_eq!(call(&mut person, json!({"op":"status"}))["reply"], "status");
        let early = call(&mut person, json!({"op":"send","thread":thread,"text":"Too soon"}));
        assert_eq!(early["reply"], "error", "{early}");
        assert_eq!(call(&mut person, request.clone())["reply"], "error");
        match cancellation {
            "cancel" => assert_eq!(
                call(&mut person, json!({"op":"cancel-project-script","run_id":id}))["reply"],
                "ok"
            ),
            "all" => assert_eq!(call(&mut person, json!({"op":"stop-all"}))["reply"], "ok"),
            "thread" => assert_eq!(call(&mut person, json!({"op":"stop","thread":thread}))["reply"], "ok"),
            _ => peer.shutdown(std::net::Shutdown::Both).unwrap(),
        }
        let stopped = script_event(&mut drawer, "stopped");
        assert_eq!(stopped["run_id"], *id, "{cancellation}");
        if cancellation != "disconnect" {
            let result = read_until(&mut peer, |v| v["reply"] == "project-script");
            assert_eq!(result["status"], "stopped", "{result}");
            assert_eq!(result["stdout"], "ready");
        }
        common::wait_until("the action’s child to stop", || !common::alive(child));
        assert!(!work.join("wrong").exists());
        assert_eq!(
            call(&mut person, json!({"op":"cancel-project-script","run_id":id}))["reply"],
            "error"
        );
    }
}

#[test]
fn stopping_an_idle_thread_stops_the_persons_attached_project_action() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, request) = launch_with_actions(
        &dir.0,
        "ask-first",
        json!([]),
        "printf ready; sleep 2; printf late > unexpected",
    );
    let mut drawer = watch(&lever);
    let mut person = handshake(&lever.person);
    write_frame(&mut peer, &request).unwrap();
    let progress = read_until(&mut drawer, |v| {
        v["event"] == "project-script" && v["stdout"] == "ready"
    });
    assert_eq!(progress["thread_id"], thread);
    assert_eq!(call(&mut person, json!({"op":"stop","thread":thread}))["reply"], "ok");
    let result = read_until(&mut peer, |v| v["reply"] == "project-script");
    assert_eq!(result["run_id"], progress["run_id"]);
    assert_eq!(result["status"], "stopped", "{result}");
    assert!(!dir.0.join("work/unexpected").exists());
}

#[test]
fn machine_activity_cannot_confirm_stop_after_a_saved_action_starts_again() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, request) =
        launch_with_actions(&dir.0, "ask-first", json!([]), "printf ready; exec sleep 8");
    let mut drawer = watch(&lever);
    let mut person = handshake(&lever.person);
    let inspect = |peer: &mut UnixStream, query: Value| {
        call(peer, json!({"op":"inspect-activity","request":1,"query":query}))["report"].clone()
    };
    let preview = json!({"action":"preview","thread":thread});
    let confirm = |report: &Value| json!({"action":"stop","thread":thread,"preview":report["preview"]});
    write_frame(&mut peer, &request).unwrap();
    let first = script_event(&mut drawer, "starting");
    let before = inspect(&mut person, preview.clone());
    assert_eq!(before["view"], "preview", "{before}");
    assert_eq!(
        call(
            &mut person,
            json!({"op":"cancel-project-script","run_id":first["run_id"]})
        )["reply"],
        "ok"
    );
    let stopped = read_until(&mut peer, |v| v["reply"] == "project-script");
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    write_frame(&mut peer, &request).unwrap();
    let second = script_event(&mut drawer, "starting");
    assert_ne!(first["run_id"], second["run_id"]);
    let stale = inspect(&mut person, confirm(&before));
    assert_eq!(stale["view"], "unavailable", "{stale}");
    let after = inspect(&mut person, preview);
    for (report, started) in [(&before, &first), (&after, &second)] {
        assert_eq!(report["targets"][0]["thread"], thread);
        assert_eq!(
            report["targets"][0]["actions"],
            json!([{"run":started["run_id"],"name":"Run tests"}])
        );
    }
    assert_ne!(before["preview"], after["preview"]);
    let machine = inspect(&mut person, json!({"action":"read"}));
    assert_eq!(machine["threads"][0]["actions"], after["targets"][0]["actions"]);
    assert_eq!(machine["threads"][0]["working"], true);
    assert!(!machine.to_string().contains("exec sleep"));
    let confirmed = inspect(&mut person, confirm(&after));
    assert_eq!(confirmed["view"], "stopped", "{confirmed}");
    let stopped = read_until(&mut peer, |v| v["reply"] == "project-script");
    assert_eq!(stopped["run_id"], second["run_id"]);
    assert_eq!(stopped["status"], "stopped", "{stopped}");
}

#[test]
fn after_a_crash_lever_ends_the_persons_action_and_the_first_message_waits_for_an_empty_group() {
    let dir = TempDir::new();
    let (mut lever, mut peer, thread, request) =
        launch_with_actions(&dir.0, "ask-first", json!([]), "printf ready; exec sleep 4");
    let mut drawer = watch(&lever);
    write_frame(&mut peer, &request).unwrap();
    read_until(&mut drawer, |v| {
        v["event"] == "project-script" && v["stdout"] == "ready"
    });
    lever.kill_and_wait();
    let groups = dir.0.join("groups");
    let project = request["project"].as_str().unwrap();
    let parent = groups.join("threads/.projects").join(project);
    let events = parent.join(&thread).join("project-action/cgroup.events");
    let kill = events.with_file_name("cgroup.kill");
    assert_eq!(fs::read(&kill).unwrap(), b"");
    let harness = parent.join(&thread).join("cgroup.kill");
    simulated_action_group(&groups, project, "t-another-lever");
    let other = parent.join("t-another-lever/project-action/cgroup.kill");
    simulated_action_group(&groups, "unrelated", &thread);
    let unrelated = groups
        .join("threads/.projects/unrelated")
        .join(&thread)
        .join("project-action/cgroup.kill");
    let occupied = |state| {
        for path in [
            &events,
            &parent.join(&thread).join("cgroup.events"),
            &parent.join("cgroup.events"),
        ] {
            fs::write(path, state).unwrap();
        }
    };
    occupied("populated 1\n");
    let (_lever, mut person) = configured_parent_with_args(
        &dir.0,
        json!({"version":"2.1.345"}),
        &["--cgroup-dir".into(), groups.display().to_string()],
    );
    assert_eq!(fs::read(&kill).unwrap(), b"1\n");
    assert_eq!(fs::read(&harness).unwrap(), b"");
    assert_eq!(fs::read(&other).unwrap(), b"");
    assert_eq!(fs::read(&unrelated).unwrap(), b"");
    let work = dir.0.join("work");
    let send = json!({"op":"send","thread":thread,"text":"Read the book","cwd":work});
    for status in [Some("populated 1\n"), Some("frozen 0\n"), None] {
        match status {
            Some(status) => fs::write(&events, status).unwrap(),
            None => fs::remove_file(&events).unwrap(),
        }
        let refused = call(&mut person, send.clone());
        assert_eq!(refused["reply"], "error", "{status:?} {refused}");
        assert_eq!(refused["code"], "working", "{refused}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("project action has stopped"),
            "{refused}"
        );
    }
    occupied("populated 0\n");
    let (sent, turn) = send_to(&mut person, Some(&thread), None, "Read the book", &work);
    assert_eq!((sent.as_str(), turn), (thread.as_str(), 1));
}

#[test]
fn a_clean_lever_shutdown_stops_an_action_before_the_first_turn_and_its_children() {
    let dir = TempDir::new();
    let command = "trap '' TERM; sleep 30 & echo $! > child; printf ready; wait";
    let (mut lever, mut peer, thread, request) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let mut drawer = watch(&lever);
    write_frame(&mut peer, &request).unwrap();
    read_until(&mut drawer, |v| {
        v["event"] == "project-script" && v["stdout"] == "ready"
    });
    let child = common::read_pid_file(&dir.0.join("work/child"));
    assert!(common::alive(child));
    let group = dir
        .0
        .join("groups/threads/.projects")
        .join(request["project"].as_str().unwrap())
        .join(thread)
        .join("project-action");
    let events = group.join("cgroup.events");
    fs::write(&events, "populated 1\n").unwrap();
    lever.signal(libc::SIGTERM);
    common::wait_until("Lever to end the action group", || {
        fs::read(group.join("cgroup.kill")).unwrap() == b"1\n"
    });
    common::wait_until("the action’s child to stop", || !common::alive(child));
    let checks = crowbar_fs::inotify::Inotify::new().unwrap();
    checks.add_watch(&events, libc::IN_ACCESS).unwrap();
    common::wait_until("Lever to recheck the populated action group", || {
        assert!(common::alive(lever.pid()), "Lever left a populated action group");
        !checks.read(4096).events.is_empty()
    });
    fs::write(events, "populated 0\n").unwrap();
    assert!(lever.wait().success());
    assert!(!common::alive(child));
}

#[test]
fn the_run_card_shows_the_saved_command_and_exact_folder_and_cannot_authorize_a_later_edit() {
    for (mode, answer, change) in [
        ("plan", "no", false),
        ("ask-first", "no", false),
        ("auto", "once", true),
        ("accept-edits", "once", false),
    ] {
        let dir = TempDir::new();
        let command = "printf run > report";
        let steps = json!([action("run","run_project_script",json!({"project":"work","script_id":"tests"})),{"step":"text","text":"Done"}]);
        let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, mode, steps, command);
        let work = dir.0.join("work");
        let (_, turn) = send_to(&mut peer, Some(&thread), None, "Run the action", &work);
        let event = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("request" | "done" | "failed"))
        });
        if mode == "plan" {
            assert_eq!(event["event"], "done", "{event}");
        } else {
            assert_eq!(event["title"], "Run this project action?", "{event}");
            let detail = event["detail"].as_str().unwrap();
            for text in [
                "Run tests",
                command,
                work.to_str().unwrap(),
                request["project"].as_str().unwrap(),
            ] {
                assert!(detail.contains(text), "{detail}");
            }
            assert!(!work.join("report").exists());
            let mut person = handshake(&lever.person);
            if change {
                let edited = call(
                    &mut person,
                    json!({"op":"update-project","project":"work","expected_revision":request["expected_revision"],
                    "scripts":[{"id":"tests","name":"Run tests","command":"printf changed > report"}]}),
                );
                assert_eq!(edited["reply"], "project-updated", "{edited}");
            }
            assert_eq!(
                call(
                    &mut person,
                    json!({"op":"answer","thread":thread,"request":event["request"],"answer":answer})
                )["reply"],
                "ok"
            );
            assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");
        }
        let allowed = answer == "once" && !change;
        assert_eq!(calls(&dir.0), json!([["run", allowed]]), "{mode}");
        assert_eq!(work.join("report").exists(), allowed, "{mode}");
        if allowed {
            assert_eq!(fs::read(work.join("report")).unwrap(), b"run");
        }
    }
}

#[test]
fn a_refused_project_action_leaves_the_thread_placement_without_reserving_its_copy() {
    let dir = TempDir::new();
    let (lever, mut peer, _, request) = launch_with_actions(&dir.0, "ask-first", json!([]), "exec sleep 30");
    let id = request["project"].clone();
    let copy = call(
        &mut peer,
        json!({"op":"create-project-copy","project":id,"key":"draft"}),
    );
    let path = &copy["copy"]["working"]["path"];
    assert!(path.is_string(), "{copy}");
    let selected = call(
        &mut peer,
        json!({"op":"launch-thread","project":id,"instance":"claude-code","model":"sonnet","mode":"ask-first","workspace":{"type":"existing_copy","path":path}}),
    );
    assert_eq!(selected["reply"], "thread-launched", "{selected}");
    let thread = selected["thread_id"].as_str().unwrap();
    let groups = dir.0.join("groups");
    simulated_action_group(&groups, id.as_str().unwrap(), thread);
    let mut declined = request.clone();
    declined["thread_id"] = json!(thread);
    declined["copy_path"] = path.clone();
    check_worker_refusal(&dir.0, &lever, &mut peer, request, declined, thread);
}

fn check_worker_refusal(
    dir: &Path,
    lever: &RunningLever,
    peer: &mut UnixStream,
    mut request: Value,
    attempt: Value,
    thread: &str,
) {
    let id = request["project"].clone();
    let launch =
        json!({"op":"launch-thread","project":id,"instance":"claude-code","model":"sonnet","mode":"ask-first"});
    let groups = dir.join("groups");
    let mut watcher = watch(lever);
    let mut clients = Vec::new();
    for index in 0..4 {
        if index != 0 {
            let other = call(peer, launch.clone());
            assert_eq!(other["reply"], "thread-launched", "{other}");
            request["thread_id"] = other["thread_id"].clone();
            simulated_action_group(&groups, id.as_str().unwrap(), request["thread_id"].as_str().unwrap());
        }
        let mut client = handshake(&lever.person);
        write_frame(&mut client, &request).unwrap();
        let started = script_event(&mut watcher, "starting");
        assert_eq!(started["thread_id"], request["thread_id"], "{started}");
        clients.push((client, started["run_id"].clone()));
    }
    let declined = call(peer, attempt);
    for (mut client, run) in clients {
        let cancel = call(peer, json!({"op":"cancel-project-script","run_id":run}));
        assert_eq!(cancel["reply"], "ok", "{cancel}");
        let stopped = read_until(&mut client, |v| v.get("reply").is_some());
        assert_eq!(stopped["status"], "stopped", "{stopped}");
    }
    assert_eq!(declined["code"], "refused", "{declined}");
    assert!(
        declined["message"].as_str().unwrap().contains("workers are busy"),
        "{declined}"
    );
    let (saved_project, saved_copy) = rusqlite::Connection::open(lever.database())
        .unwrap()
        .query_row(
            "SELECT json_extract(value,'$.project'),json_extract(value,'$.copy') FROM meta WHERE key='process_group:'||?1",
            [thread],
            |row| Ok((row.get::<_,String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .unwrap();
    assert_eq!(saved_project, id);
    assert_eq!(saved_copy, None, "an action that never started left its copy reserved");
}

#[test]
fn managed_copy_actions_check_the_source_and_never_retry_in_the_original() {
    let dir = TempDir::new();
    let command = "pwd; printf changed > page; printf error >&2; exit 6";
    let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, "full-access", json!([]), command);
    let work = dir.0.join("work");
    fs::write(work.join("page"), "original").unwrap();
    let mut drawer = watch(&lever);
    let id = &request["project"];
    let copy = call(&mut peer, json!({"op":"create-project-copy","project":id,"key":"work"}));
    let path = Path::new(copy["copy"]["working"]["path"].as_str().unwrap());
    assert_eq!(fs::read(path.join("page")).unwrap(), b"original");
    let other = dir.0.join("other");
    fs::create_dir(&other).unwrap();
    let other_id = call(&mut peer, json!({"op":"open-project","path":other}))["project"].clone();
    let foreign = call(
        &mut peer,
        json!({"op":"create-project-copy","project":other_id,"key":"other"}),
    )["copy"]["working"]["path"]
        .clone();
    let run = |name, folder| {
        action(
            name,
            "run_project_script",
            json!({"project":"work","script_id":"tests","copy_path":folder}),
        )
    };
    let steps = json!([run("unregistered",json!(other)),run("foreign",foreign.clone()),run("copy",json!(path)),{"step":"text","text":"Checked"}]);
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{"contains":"Run the action","steps":steps}]}),
    );
    let (_, turn) = send_to(&mut peer, Some(&thread), None, "Run the action", &work);
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        calls(&dir.0),
        json!([["unregistered", false], ["foreign", false], ["copy", false]]),
        "{events:?}"
    );
    let failed = script_event(&mut drawer, "failed");
    assert_eq!(failed["cwd"], json!(path));
    assert_eq!(failed["stdout"], format!("{}\n", path.display()));
    let saved = rusqlite::Connection::open(lever.database())
        .unwrap()
        .query_row(
            "SELECT json_extract(value,'$.copy') FROM meta WHERE key='process_group:'||?1",
            [&thread],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap();
    assert_eq!(saved, None, "a completed command left its destination reserved");
    assert_eq!(failed["exit_code"], 6);
    assert_eq!(failed["stderr"], "error");
    assert_eq!(fs::read(path.join("page")).unwrap(), b"changed");
    assert_eq!(fs::read(work.join("page")).unwrap(), b"original");
    assert!(!Path::new(foreign.as_str().unwrap()).join("page").exists());
    assert!(!other.join("page").exists());
    fs::rename(path, dir.0.join("kept")).unwrap();
    fs::create_dir(path).unwrap();
    let rejected = call(
        &mut peer,
        json!({"op":"run-project-script","project":id,"script_id":"tests","copy_path":path,"expected_revision":request["expected_revision"]}),
    );
    assert_eq!(rejected["reply"], "error", "{rejected}");
    assert!(!path.join("page").exists());
    assert_eq!(fs::read(work.join("page")).unwrap(), b"original");
    assert_eq!(fs::read(dir.0.join("kept/page")).unwrap(), b"changed");
}

#[test]
fn side_in_a_managed_copy_asks_to_run_the_saved_action_in_that_copy() {
    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    let run = action(
        "check",
        "run_project_script",
        json!({"project":"work","script_id":"tests"}),
    );
    let (lever, mut peer) = configured_parent(
        &dir.0,
        json!({"version":"2.1.345","rules":[{"contains":"Run the action","steps":[run,{"step":"text","text":"Done"}]}]}),
    );
    let project = call(&mut peer, json!({"op":"open-project","path":work}))["project"].clone();
    let saved = call(
        &mut peer,
        json!({"op":"update-project","project":project,"scripts":[{"id":"tests","name":"Check folder","command":"pwd"}]}),
    );
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    let started = call(
        &mut peer,
        json!({"op":"launch-thread","project":project,"workspace":{"type":"copy"},"instance":"claude-code",
               "model":"sonnet","mode":"ask-first","effort":"high","message":"Read the draft"}),
    );
    assert_eq!(started["reply"], "thread-launched", "{started}");
    let parent = started["thread_id"].as_str().unwrap();
    common::wait_until("the parent to finish", || {
        resume(&mut peer, parent)["turns"][0]["state"] == "done"
    });
    let mut drawer = handshake(&lever.surface);
    let question = call(
        &mut drawer,
        json!({"op":"ask-side","source":{"thread":parent,"instance":"claude-code","cwd":started["cwd"],
              "model":"sonnet","effort":"high","project":project},"draft_key":format!("{:032x}", 1),"text":"Run the action"}),
    );
    assert_eq!(question["reply"], "sent", "{question}");
    let child = question["thread"].as_str().unwrap();
    let card = read_until(&mut drawer, |v| {
        v["thread"] == child && matches!(v["event"].as_str(), Some("request" | "done" | "failed"))
    });
    assert_eq!(card["title"], "Run this project action?", "{card}");
    let detail = card["detail"].as_str().unwrap();
    for (label, field) in [
        ("Project folder", "copy_source"),
        ("Managed copy", "copy_id"),
        ("Run in", "copy_path"),
    ] {
        assert!(
            detail.contains(&format!("{label}    {}", started[field].as_str().unwrap())),
            "{detail}"
        );
    }
    let refused = call(
        &mut peer,
        json!({"op":"answer","thread":child,"request":card["request"],"answer":"no"}),
    );
    assert_eq!(refused["reply"], "ok", "{refused}");
    let events = turn_events(&mut drawer, child, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(calls(&dir.0), json!([["check", false]]));
}

#[test]
fn approving_a_run_after_its_copy_is_replaced_does_not_run_in_any_folder() {
    let dir = TempDir::new();
    let command = "printf done > report";
    let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let id = &request["project"];
    let copy = call(
        &mut peer,
        json!({"op":"create-project-copy","project":id,"key":"review"}),
    );
    let path = Path::new(copy["copy"]["working"]["path"].as_str().unwrap());
    let run = action(
        "review",
        "run_project_script",
        json!({"project":id,"script_id":"tests","copy_path":path}),
    );
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{"contains":"Run the action","steps":[run,{"step":"text","text":"Done"}]}]}),
    );
    let work = dir.0.join("work");
    let (_, turn) = send_to(&mut peer, Some(&thread), None, "Run the action", &work);
    let card = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "done" | "failed"))
    });
    assert_eq!(card["title"], "Run this project action?", "{card}");
    let detail = card["detail"].as_str().unwrap();
    for text in [command, path.to_str().unwrap(), copy["copy"]["id"].as_str().unwrap()] {
        assert!(detail.contains(text), "{detail}");
    }
    let kept = dir.0.join("kept");
    fs::rename(path, &kept).unwrap();
    fs::create_dir(path).unwrap();
    let mut person = handshake(&lever.person);
    let answered = call(
        &mut person,
        json!({"op":"answer","thread":thread,"request":card["request"],"answer":"once"}),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(calls(&dir.0), json!([["review", false]]));
    for folder in [path, &work, &kept] {
        assert!(!folder.join("report").exists());
    }
}

#[test]
fn a_stale_revision_an_unknown_action_and_a_missing_control_group_start_nothing() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, request) = launch_with_actions(&dir.0, "ask-first", json!([]), "printf run > report");
    let mut drawer = handshake(&lever.surface);
    let mut alone = request.clone();
    alone.as_object_mut().unwrap().remove("thread_id");
    let accepted = call(&mut drawer, alone.clone());
    assert_ne!(accepted["code"], "unauthorized", "{accepted}");
    for (field, value) in [("thread_id", json!(thread)), ("setup", json!(true))] {
        let mut run = alone.clone();
        run[field] = value;
        let refused = call(&mut drawer, run);
        assert_eq!(refused["code"], "unauthorized", "{field} {refused}");
    }
    for bad in [
        json!({"expected_revision":"old"}),
        json!({"script_id":"other"}),
        json!({"command":"true"}),
        json!({"thread_id":"t-unknown"}),
        json!({"setup":true}),
        json!({"copy_path":dir.0.join("work")}),
        json!({"request_id":""}),
        json!({"request_id":" "}),
        json!({"request_id":"two\nlines"}),
        json!({"request_id":"x".repeat(129)}),
        json!({"request_id":7}),
    ] {
        let mut run = request.clone();
        run.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        let result = call(&mut peer, run);
        assert_eq!(result["reply"], "error", "{result}");
        if bad["expected_revision"] == "old" {
            let message = result["message"].as_str().unwrap();
            assert_eq!(result["code"], "project-changed", "{result}");
            assert!(message.contains("Review its command and folder"), "{message}");
            assert!(!message.contains("list_projects"), "{message}");
        }
    }
    fs::remove_file(
        dir.0
            .join("groups/threads/.projects")
            .join(request["project"].as_str().unwrap())
            .join(thread)
            .join("project-action/cgroup.procs"),
    )
    .unwrap();
    let result = call(&mut peer, request);
    assert_eq!(result["status"], "failed", "{result}");
    assert!(result["diagnostic"].as_str().unwrap().contains("control group"));
    assert!(!dir.0.join("work/report").exists());
}

#[test]
fn only_the_reviewed_copy_accepts_setup_in_its_fresh_threads_group_and_keeps_the_result_on_failure() {
    let dir = TempDir::new();
    let command = "printf unique > draft; pwd; exit 11";
    let (_lever, mut peer, _, request) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let project_id = &request["project"];
    let mut setups = Vec::new();
    for key in ["reviewed", "other"] {
        let copy = call(
            &mut peer,
            json!({"op":"create-project-copy","project":project_id,"key":key}),
        );
        let path = &copy["copy"]["working"]["path"];
        assert!(path.is_string(), "{copy}");
        let launch = call(
            &mut peer,
            json!({"op":"launch-thread","project":project_id,"workspace":{"type":"existing_copy","path":path},"instance":"claude-code","model":"sonnet","mode":"ask-first"}),
        );
        assert_eq!(launch["copy_id"], copy["copy"]["id"], "{launch}");
        assert_eq!(launch["reply"], "thread-launched", "{launch}");
        assert_eq!(launch["project_id"], *project_id, "{launch}");
        let thread = launch["thread_id"].as_str().unwrap();
        simulated_action_group(&dir.0.join("groups"), project_id.as_str().unwrap(), thread);
        setups.push(json!({"op":"run-project-script","project":project_id,"script_id":"tests","thread_id":thread,"setup":true,"copy_path":path}));
    }
    let saved = project(&mut peer);
    setups[0]["expected_revision"] = saved["revision"].clone();
    let untrusted = call(&mut peer, setups[0].clone());
    assert_eq!(untrusted["reply"], "error", "{untrusted}");
    assert!(untrusted["message"].as_str().unwrap().contains("trust"));
    let approved = call(
        &mut peer,
        json!({"op":"update-project","project":project_id,"expected_revision":saved["revision"],"trusted_setup":[{
            "script_id":"tests","command":command,"copy_path":setups[0]["copy_path"]
        }]}),
    );
    assert_eq!(approved["reply"], "project-updated", "{approved}");
    for run in &mut setups {
        run["expected_revision"] = approved["revision"].clone();
    }
    let mut unbound = setups[0].clone();
    unbound.as_object_mut().unwrap().remove("thread_id");
    let denied = call(&mut peer, unbound);
    assert_eq!(denied["reply"], "error", "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("thread"));
    let refused = call(&mut peer, setups[1].clone());
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("trust"));
    let result = call(&mut peer, setups[0].clone());
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["exit_code"], 11, "{result}");
    assert_eq!(result["cwd"], setups[0]["copy_path"]);
    assert_eq!(result["thread_id"], setups[0]["thread_id"]);
    assert!(result["diagnostic"].as_str().unwrap().contains("retry setup"));
    let path = Path::new(setups[0]["copy_path"].as_str().unwrap());
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"unique");
    assert!(
        !Path::new(setups[1]["copy_path"].as_str().unwrap())
            .join("draft")
            .exists()
    );
    assert!(!dir.0.join("work/draft").exists());
    let record = resume(&mut peer, result["thread_id"].as_str().unwrap());
    assert_eq!(record["turns"], json!([]));
    assert!(calls(&dir.0).as_array().unwrap().is_empty());
}

#[test]
fn an_enclosing_limit_on_another_registered_folder_applies_to_discovery_removal_and_execution() {
    let dir = TempDir::new();
    let (_lever, mut peer, thread, request) = launch_with_actions(&dir.0, "full-access", json!([]), "pwd");
    let parent = dir.0.join("drafts");
    let extra = parent.join("book");
    fs::create_dir_all(&extra).unwrap();
    let id = &request["project"];
    assert_eq!(
        call(&mut peer, json!({"op":"add-project-folder","project":id,"path":extra}))["reply"],
        "project-saved"
    );
    let current = project(&mut peer);
    let saved = call(
        &mut peer,
        json!({"op":"update-project","project":id,"expected_revision":current["revision"],
        "scripts":[{"id":"tests","name":"Run tests","command":"printf changed > page","folder":extra}]}),
    );
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    let limits = json!([{"folder":parent,"allowed":[]},{"folder":extra,"allowed":["claude-code"]}]);
    let limited = call(
        &mut peer,
        json!({"op":"set-project-delegation","expected":[],"projects":limits}),
    );
    assert_eq!(limited["reply"], "ok", "{limited}");
    let steps = json!([
        action("list","list_projects",json!({})),
        action("run","run_project_script",json!({"project":id,"script_id":"tests"})),
        action("remove","update_project",json!({"project":id,"expected_revision":saved["revision"],"scripts":[]})),
        {"step":"text","text":"Checked"}
    ]);
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{"contains":"Run the action","steps":steps}]}),
    );
    let (_, turn) = send_to(&mut peer, Some(&thread), None, "Run the action", &dir.0.join("work"));
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        calls(&dir.0),
        json!([["list", false], ["run", false], ["remove", false]])
    );
    assert_eq!(project(&mut peer)["revision"], saved["revision"]);
    assert!(!extra.join("page").exists());
    assert!(!dir.0.join("work/page").exists());
}

#[test]
fn a_thread_working_in_a_copy_defaults_to_that_copy_and_never_runs_in_an_unrelated_source() {
    let dir = TempDir::new();
    let command = r#"pwd; printf '%s' "$CROWBAR_THREAD_ID" > runs"#;
    let run = |id| action(id, "run_project_script", json!({"project":"work","script_id":id}));
    let steps = json!([run("tests"),run("unrelated"),{"step":"text","text":"Done"}]);
    let (lever, mut person, _, request) = launch_with_actions(&dir.0, "full-access", steps, command);
    let id = &request["project"];
    let extra = dir.0.join("notes");
    fs::create_dir(&extra).unwrap();
    assert_eq!(
        call(
            &mut person,
            json!({"op":"add-project-folder","project":id,"path":extra})
        )["reply"],
        "project-saved"
    );
    let saved = project(&mut person);
    let edited = call(
        &mut person,
        json!({
            "op":"update-project","project":id,"expected_revision":saved["revision"],
            "scripts":[saved["scripts"][0],{"name":"Other root","id":"unrelated","command":"printf wrong > runs","folder":extra}]
        }),
    );
    assert_eq!(edited["reply"], "project-updated", "{edited}");
    let copy = call(
        &mut person,
        json!({"op":"create-project-copy","project":id,"key":"fixture"}),
    );
    let path = Path::new(copy["copy"]["working"]["path"].as_str().unwrap());
    let launched = call(
        &mut person,
        json!({"op":"launch-thread","project":id,"instance":"claude-code","model":"sonnet",
        "mode":"full-access","workspace":{"type":"existing_copy","path":path}}),
    );
    let thread = launched["thread_id"].as_str().unwrap();
    simulated_action_group(&dir.0.join("groups"), id.as_str().unwrap(), thread);
    let mut drawer = watch(&lever);
    let (_, turn) = send_to(&mut person, Some(thread), None, "Run the action", path);
    let events = turn_events(&mut person, thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(!dir.0.join("work/runs").exists());
    assert!(!extra.join("runs").exists());
    assert_eq!(
        calls(&dir.0),
        json!([["tests", true], ["unrelated", false]]),
        "{events:?}"
    );
    assert_eq!(fs::read_to_string(path.join("runs")).unwrap(), thread);
    let outcome = script_event(&mut drawer, "succeeded");
    assert_eq!(outcome["cwd"], json!(path));
    assert_eq!(outcome["thread_id"], thread);
    assert_eq!(outcome["stdout"], format!("{}\n", path.display()));
}

#[test]
fn a_second_project_action_in_the_same_thread_reports_the_busy_worker() {
    let dir = TempDir::new();
    let (lever, mut peer, _, request) = launch_with_actions(&dir.0, "ask-first", json!([]), "exec sleep 30");
    let mut first = handshake(&lever.person);
    let mut watcher = watch(&lever);
    write_frame(&mut first, &request).unwrap();
    let running = script_event(&mut watcher, "starting");
    let refused = call(&mut peer, request);
    let cancel = call(
        &mut peer,
        json!({"op":"cancel-project-script","run_id":running["run_id"]}),
    );
    assert_eq!(cancel["reply"], "ok", "{cancel}");
    let stopped = read_until(&mut first, |v| v.get("reply").is_some());
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("Another action is running"),
        "{refused}"
    );
}
